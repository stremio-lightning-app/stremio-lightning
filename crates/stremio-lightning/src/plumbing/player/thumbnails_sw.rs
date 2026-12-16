//! Headless `libmpv` software-render frame extractor (`MPV_RENDER_API_TYPE_SW`).
//! Runs on a dedicated worker thread with zero OpenGL context and zero temp files.

use std::ffi::{c_int, c_void};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use libmpv2::events::Event;
use libmpv2::Mpv;
use libmpv2_sys::{
    mpv_render_context, mpv_render_context_create, mpv_render_context_free,
    mpv_render_context_render, mpv_render_context_update, mpv_render_param,
    mpv_render_param_type_MPV_RENDER_PARAM_API_TYPE,
    mpv_render_param_type_MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
    mpv_render_param_type_MPV_RENDER_PARAM_INVALID,
    mpv_render_param_type_MPV_RENDER_PARAM_SW_FORMAT,
    mpv_render_param_type_MPV_RENDER_PARAM_SW_POINTER,
    mpv_render_param_type_MPV_RENDER_PARAM_SW_SIZE,
    mpv_render_param_type_MPV_RENDER_PARAM_SW_STRIDE, MPV_RENDER_API_TYPE_SW,
};

pub(crate) const DEFAULT_THUMB_WIDTH: u32 = 240;
const FALLBACK_THUMB_HEIGHT: u32 = 135;
const MIN_THUMB_DIM: u32 = 16;
const LOAD_TIMEOUT: Duration = Duration::from_secs(6);
const SEEK_TIMEOUT: Duration = Duration::from_secs(3);
const SW_FORMAT_RGB0: &[u8; 5] = b"rgb0\0";

/// One decoded preview frame in packed RGBA8 format (opaque alpha).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DecodedThumb {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgba: Vec<u8>,
}

/// Computes aspect-preserving target dimensions clamped to `max_width` (even width/height).
#[must_use]
pub(crate) fn target_dimensions(video_w: i64, video_h: i64, max_width: u32) -> (u32, u32) {
    let cap = max_width.max(MIN_THUMB_DIM);
    if video_w <= 0 || video_h <= 0 {
        return (cap, FALLBACK_THUMB_HEIGHT.min(cap));
    }
    let ratio = (video_h as f64) / (video_w as f64);
    let raw_h = ((f64::from(cap)) * ratio).round();
    let clamped_h = (raw_h as u32).clamp(MIN_THUMB_DIM, cap * 2);
    let even_w = (cap & !1).max(MIN_THUMB_DIM);
    let even_h = (clamped_h & !1).max(MIN_THUMB_DIM);
    (even_w, even_h)
}

/// Converts `rgb0` pixel words (4-byte aligned from `MPV_RENDER_API_TYPE_SW`) into packed RGBA8.
fn rgb0_words_to_rgba(words: &[u32]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(words.len() * 4);
    for word in words {
        let [r, g, b, _] = word.to_ne_bytes();
        rgba.extend_from_slice(&[r, g, b, 255]);
    }
    rgba
}

/// Owns a headless `Mpv` core and its `MPV_RENDER_API_TYPE_SW` context.
/// `render_ctx` is explicitly freed in `Drop` before `mpv` drops (per `render.h`).
pub(crate) struct SwMpvRenderer {
    render_ctx: *mut mpv_render_context,
    mpv: Mpv,
}

impl SwMpvRenderer {
    pub(crate) fn open(http_header_fields: Option<&str>) -> Result<Self, String> {
        let mut mpv = Mpv::with_initializer(|init| {
            init.set_property("vo", "libmpv")?;
            init.set_property("aid", "no")?;
            init.set_property("sid", "no")?;
            init.set_property("hwdec", "no")?;
            init.set_property("hr-seek", "no")?;
            init.set_property("osc", "no")?;
            init.set_property("input-default-bindings", "no")?;
            init.set_property("input-vo-keyboard", "no")?;
            init.set_property("keep-open", "yes")?;
            init.set_property("pause", "yes")?;
            init.set_property("quiet", "yes")?;
            init.set_property("cache", "no")?;
            init.set_property("demuxer-readahead-secs", "2")?;
            if let Some(headers) = http_header_fields {
                init.set_property("http-header-fields", headers)?;
            }
            let _ = init.set_property("media-controls", "no");
            Ok(())
        })
        .map_err(|err| format!("could not start thumbnail mpv: {err}"))?;

        let mut render_ctx: *mut mpv_render_context = ptr::null_mut();
        let mut params = [
            mpv_render_param {
                type_: mpv_render_param_type_MPV_RENDER_PARAM_API_TYPE,
                data: MPV_RENDER_API_TYPE_SW.as_ptr().cast_mut().cast::<c_void>(),
            },
            mpv_render_param {
                type_: mpv_render_param_type_MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];

        // SAFETY: `mpv.ctx` is a valid initialized `mpv_handle` and `params` is null-terminated.
        let status = unsafe {
            mpv_render_context_create(&mut render_ctx, mpv.ctx.as_mut(), params.as_mut_ptr())
        };
        if status < 0 || render_ctx.is_null() {
            return Err(format!(
                "could not create mpv software render context (status {status})"
            ));
        }

        Ok(Self { render_ctx, mpv })
    }

    pub(crate) fn load(&mut self, url: &str, cancelled: &AtomicBool) -> Result<(), String> {
        self.mpv
            .command("loadfile", &[url, "replace"])
            .map_err(|err| format!("thumbnail loadfile failed: {err}"))?;
        let deadline = Instant::now() + LOAD_TIMEOUT;
        while Instant::now() < deadline {
            if cancelled.load(Ordering::Relaxed) {
                return Err("cancelled".to_owned());
            }
            match self.mpv.wait_event(0.05) {
                Some(Ok(Event::FileLoaded)) => return Ok(()),
                Some(Ok(Event::EndFile(_))) => {
                    return Err("thumbnail stream ended before loading".to_owned());
                }
                _ => {}
            }
        }
        Err("thumbnail stream load timed out".to_owned())
    }

    pub(crate) fn extract<F>(
        &mut self,
        time_secs: f64,
        max_width: u32,
        should_abort: F,
    ) -> Option<DecodedThumb>
    where
        F: Fn() -> bool,
    {
        if should_abort() {
            return None;
        }
        let target = format!("{:.3}", time_secs.max(0.0));
        self.mpv
            .command("seek", &[target.as_str(), "absolute+keyframes"])
            .ok()?;

        let deadline = Instant::now() + SEEK_TIMEOUT;
        let mut ready = false;
        while Instant::now() < deadline {
            if should_abort() {
                return None;
            }
            match self.mpv.wait_event(0.05) {
                Some(Ok(Event::PlaybackRestart)) => {
                    ready = true;
                    break;
                }
                Some(Ok(Event::EndFile(_))) => return None,
                _ => {}
            }
        }
        if !ready || should_abort() {
            return None;
        }

        let video_w = self
            .mpv
            .get_property::<i64>("dwidth")
            .or_else(|_| self.mpv.get_property::<i64>("width"))
            .unwrap_or(0);
        let video_h = self
            .mpv
            .get_property::<i64>("dheight")
            .or_else(|_| self.mpv.get_property::<i64>("height"))
            .unwrap_or(0);
        let (width, height) = target_dimensions(video_w, video_h, max_width);
        self.render_rgba(width, height)
    }

    fn render_rgba(&self, width: u32, height: u32) -> Option<DecodedThumb> {
        let mut words = vec![0u32; (width as usize).checked_mul(height as usize)?];
        let mut size: [c_int; 2] = [width as c_int, height as c_int];
        let mut stride: usize = (width as usize).checked_mul(4)?;
        let mut block: c_int = 0;

        let mut params = [
            mpv_render_param {
                type_: mpv_render_param_type_MPV_RENDER_PARAM_SW_SIZE,
                data: size.as_mut_ptr().cast::<c_void>(),
            },
            mpv_render_param {
                type_: mpv_render_param_type_MPV_RENDER_PARAM_SW_FORMAT,
                data: SW_FORMAT_RGB0.as_ptr().cast_mut().cast::<c_void>(),
            },
            mpv_render_param {
                type_: mpv_render_param_type_MPV_RENDER_PARAM_SW_STRIDE,
                data: (&mut stride as *mut usize).cast::<c_void>(),
            },
            mpv_render_param {
                type_: mpv_render_param_type_MPV_RENDER_PARAM_SW_POINTER,
                data: words.as_mut_ptr().cast::<c_void>(),
            },
            mpv_render_param {
                type_: mpv_render_param_type_MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                data: (&mut block as *mut c_int).cast::<c_void>(),
            },
            mpv_render_param {
                type_: mpv_render_param_type_MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];

        // SAFETY: `render_ctx` is valid, `words` is 4-byte aligned with `stride * height` bytes,
        // and all pointers outlive the synchronous `mpv_render_context_render` call.
        let status = unsafe {
            let _ = mpv_render_context_update(self.render_ctx);
            mpv_render_context_render(self.render_ctx, params.as_mut_ptr())
        };
        if status < 0 {
            return None;
        }

        Some(DecodedThumb {
            width,
            height,
            rgba: rgb0_words_to_rgba(&words),
        })
    }
}

impl Drop for SwMpvRenderer {
    fn drop(&mut self) {
        if !self.render_ctx.is_null() {
            // SAFETY: `render_ctx` is freed once before `self.mpv` drops.
            unsafe { mpv_render_context_free(self.render_ctx) };
            self.render_ctx = ptr::null_mut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{rgb0_words_to_rgba, target_dimensions, DEFAULT_THUMB_WIDTH};

    #[test]
    fn target_dimensions_preserves_aspect_ratio_and_even_bounds() {
        assert_eq!(
            target_dimensions(1920, 1080, DEFAULT_THUMB_WIDTH),
            (240, 134)
        );
        assert_eq!(
            target_dimensions(1440, 1080, DEFAULT_THUMB_WIDTH),
            (240, 180)
        );
        assert_eq!(
            target_dimensions(2560, 1080, DEFAULT_THUMB_WIDTH),
            (240, 100)
        );
        assert_eq!(target_dimensions(0, 0, DEFAULT_THUMB_WIDTH), (240, 135));
    }

    #[test]
    fn rgb0_words_to_rgba_forces_opaque_alpha() {
        let pixel = u32::from_ne_bytes([12, 34, 56, 0]);
        assert_eq!(rgb0_words_to_rgba(&[pixel]), vec![12, 34, 56, 255]);
    }
}
