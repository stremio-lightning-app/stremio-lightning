//! Pure MPRIS metadata, property, time, volume, and bus-name mapping helpers for Linux.

use mpris_server::{Metadata, PlaybackStatus as MprisStatus, Time, TrackId};

use super::{MediaMetadata, PlaybackStatus};

/// Flatpak / desktop application ID used for `DesktopEntry` and the primary MPRIS bus name.
pub(crate) const APP_ID: &str = "io.github.stremio_lightning_app.stremio-lightning";

/// Human-readable player name exposed via `org.mpris.MediaPlayer2.Identity`.
pub(crate) const IDENTITY: &str = "Stremio Lightning";

/// Standard MPRIS D-Bus well-known name prefix.
#[cfg(test)]
const BUS_NAME_PREFIX: &str = "org.mpris.MediaPlayer2.";

/// D-Bus object path used for the active playback track (never under `/org/mpris`).
const ACTIVE_TRACK_PATH: &str = "/io/github/stremio_lightning_app/stremio_lightning/Track/Active";

pub(crate) fn primary_bus_suffix() -> &'static str {
    APP_ID
}

pub(crate) fn fallback_bus_suffix(pid: u32) -> String {
    format!("{APP_ID}.instance{pid}")
}

#[cfg(test)]
pub(crate) fn format_bus_name(suffix: &str) -> String {
    format!("{BUS_NAME_PREFIX}{suffix}")
}

pub(crate) fn active_track_id() -> TrackId {
    TrackId::try_from(ACTIVE_TRACK_PATH).expect("static active track path is valid D-Bus path")
}

pub(crate) fn map_playback_status(status: PlaybackStatus) -> MprisStatus {
    match status {
        PlaybackStatus::Playing => MprisStatus::Playing,
        PlaybackStatus::Paused => MprisStatus::Paused,
        PlaybackStatus::Stopped => MprisStatus::Stopped,
    }
}

pub(crate) fn secs_to_time(secs: f64) -> Time {
    if !secs.is_finite() {
        return Time::ZERO;
    }
    let micros = (secs * 1_000_000.0).round();
    let clamped = micros.clamp(i64::MIN as f64, i64::MAX as f64) as i64;
    Time::from_micros(clamped)
}

pub(crate) fn time_to_secs(time: Time) -> f64 {
    time.as_micros() as f64 / 1_000_000.0
}

pub(crate) fn clamp_volume(volume: f64) -> f64 {
    if volume.is_finite() {
        volume.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

pub(crate) fn empty_metadata() -> Metadata {
    Metadata::builder().trackid(TrackId::NO_TRACK).build()
}

pub(crate) fn build_metadata(meta: &MediaMetadata, duration_secs: Option<f64>) -> Metadata {
    let mut builder = Metadata::builder().trackid(active_track_id());

    if !meta.title.is_empty() {
        builder = builder.title(meta.title.clone());
    }
    if let Some(artist) = meta.artist.as_deref().filter(|a| !a.is_empty()) {
        builder = builder.artist([artist]);
    }
    if let Some(album) = meta.album.as_deref().filter(|a| !a.is_empty()) {
        builder = builder.album(album);
    }
    if let Some(art_url) = meta.artwork_url.as_deref().filter(|u| !u.is_empty()) {
        builder = builder.art_url(art_url);
    }
    if let Some(dur) = duration_secs.filter(|d| d.is_finite() && *d > 0.0) {
        builder = builder.length(secs_to_time(dur));
    }

    builder.build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bus_name_formatting_matches_flatpak_app_id_and_instance_fallback() {
        assert_eq!(
            format_bus_name(primary_bus_suffix()),
            "org.mpris.MediaPlayer2.io.github.stremio_lightning_app.stremio-lightning"
        );
        assert_eq!(
            format_bus_name(&fallback_bus_suffix(4242)),
            "org.mpris.MediaPlayer2.io.github.stremio_lightning_app.stremio-lightning.instance4242"
        );
    }

    #[test]
    fn metadata_mapping_sets_trackid_title_artist_album_art_url_and_length() {
        let input = MediaMetadata {
            title: "Good News About Hell (1x1)".to_owned(),
            artist: Some("Severance".to_owned()),
            album: Some("Season 1".to_owned()),
            artwork_url: Some(
                "https://images.metahub.space/poster/medium/tt11280740/img".to_owned(),
            ),
        };

        let m = build_metadata(&input, Some(3420.5));
        assert_eq!(m.trackid(), Some(active_track_id()));
        assert_eq!(m.title(), Some("Good News About Hell (1x1)"));
        assert_eq!(m.artist(), Some(vec!["Severance".to_owned()]));
        assert_eq!(m.album(), Some("Season 1"));
        assert_eq!(
            m.art_url().as_deref(),
            Some("https://images.metahub.space/poster/medium/tt11280740/img")
        );
        assert_eq!(m.length(), Some(Time::from_micros(3_420_500_000)));
    }

    #[test]
    fn metadata_mapping_omits_empty_optional_fields_and_invalid_duration() {
        let input = MediaMetadata {
            title: "Dune: Part Two".to_owned(),
            artist: Some(String::new()),
            album: None,
            artwork_url: None,
        };

        let m = build_metadata(&input, Some(0.0));
        assert_eq!(m.trackid(), Some(active_track_id()));
        assert_eq!(m.title(), Some("Dune: Part Two"));
        assert_eq!(m.artist(), None);
        assert_eq!(m.album(), None);
        assert_eq!(m.art_url(), None);
        assert_eq!(m.length(), None);

        let cleared = empty_metadata();
        assert_eq!(cleared.trackid(), Some(TrackId::NO_TRACK));
        assert_eq!(cleared.title(), None);
    }

    #[test]
    fn playback_status_and_time_conversions_round_trip() {
        assert_eq!(
            map_playback_status(PlaybackStatus::Playing),
            MprisStatus::Playing
        );
        assert_eq!(
            map_playback_status(PlaybackStatus::Paused),
            MprisStatus::Paused
        );
        assert_eq!(
            map_playback_status(PlaybackStatus::Stopped),
            MprisStatus::Stopped
        );

        assert_eq!(secs_to_time(12.5), Time::from_micros(12_500_000));
        assert_eq!(secs_to_time(-5.25), Time::from_micros(-5_250_000));
        assert_eq!(secs_to_time(f64::NAN), Time::ZERO);
        assert_eq!(secs_to_time(f64::INFINITY), Time::ZERO);
        assert!((time_to_secs(Time::from_micros(12_500_000)) - 12.5).abs() < 1e-9);
    }

    #[test]
    fn volume_clamping_bounds_to_unit_interval_and_handles_non_finite() {
        assert_eq!(clamp_volume(-0.25), 0.0);
        assert_eq!(clamp_volume(0.0), 0.0);
        assert_eq!(clamp_volume(0.65), 0.65);
        assert_eq!(clamp_volume(1.0), 1.0);
        assert_eq!(clamp_volume(1.5), 1.0);
        assert_eq!(clamp_volume(f64::NAN), 0.0);
        assert_eq!(clamp_volume(f64::INFINITY), 0.0);
    }
}
