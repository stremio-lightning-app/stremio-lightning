//! Pure metadata formatting and spoiler-safe artwork URL resolution for the OS Media Session.

use super::MediaMetadata;

/// Formats OS Media Session metadata matching official Stremio Web conventions:
/// - Episodes: `title = "{video.title} ({season}x{episode})"` (omitting empty parts, using
///   `SPECIAL N` for Season 0 Specials) and `artist = Some(series_name)`.
/// - Films: `title = film_name` and `artist = None`.
pub fn format_metadata(
    meta_name: &str,
    video_title: Option<&str>,
    season_episode: Option<(u32, u32)>,
    artwork_url: Option<String>,
) -> MediaMetadata {
    let name = meta_name.trim();
    let ep_title = video_title.map(str::trim).unwrap_or("");

    match season_episode {
        Some((season, episode)) => {
            let code = if season == 0 {
                format!("SPECIAL {episode}")
            } else {
                format!("{season}x{episode}")
            };
            let title = if ep_title.is_empty() {
                code
            } else {
                format!("{ep_title} ({code})")
            };
            MediaMetadata {
                title,
                artist: (!name.is_empty()).then(|| name.to_owned()),
                album: None,
                artwork_url,
            }
        }
        None => MediaMetadata {
            title: if !name.is_empty() {
                name.to_owned()
            } else {
                ep_title.to_owned()
            },
            artist: None,
            album: None,
            artwork_url,
        },
    }
}

/// Resolves spoiler-safe artwork strictly in `poster -> background -> logo` order.
/// Episode thumbnails are intentionally excluded so spoilers never appear on lock screens.
pub fn resolve_artwork_url(
    poster: Option<&str>,
    background: Option<&str>,
    logo: Option<&str>,
) -> Option<String> {
    [poster, background, logo]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|u| u.starts_with("http://") || u.starts_with("https://"))
        .map(str::to_owned)
}
