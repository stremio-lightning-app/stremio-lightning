use chrono::TimeZone;

use super::*;

fn video(id: &str, season: u32, episode: u32, title: &str) -> Video {
    Video {
        id: id.to_owned(),
        title: title.to_owned(),
        released: None,
        overview: None,
        thumbnail: None,
        streams: vec![],
        series_info: Some(SeriesInfo { season, episode }),
        epg_info: None,
        trailer_streams: vec![],
    }
}

fn video_released(
    id: &str,
    season: u32,
    episode: u32,
    title: &str,
    released: DateTime<Utc>,
) -> Video {
    Video {
        released: Some(released),
        ..video(id, season, episode, title)
    }
}

fn film(id: &str, title: &str) -> Video {
    Video {
        series_info: None,
        ..video(id, 0, 0, title)
    }
}

fn dt(year: i32, month: u32, day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, 0, 0, 0).unwrap()
}

#[test]
fn seasons_order_and_default_selection() {
    let vs = [
        video("a", 1, 1, "Pilot"),
        video("b", 1, 2, "Second"),
        video("c", 2, 1, "Next year"),
        video("s", 0, 1, "Bonus"),
    ];
    let listed: Vec<_> = seasons(&vs)
        .into_iter()
        .map(|s| (s.number, s.label))
        .collect();
    assert_eq!(
        listed,
        [
            (1, "Season 1".into()),
            (2, "Season 2".into()),
            (0, "Special".into())
        ]
    );
    assert_eq!(default_season(&vs, Some("c")), Some(2));
    assert_eq!(
        default_season(&[video("s", 0, 1, "B"), video("a", 1, 1, "P")], None),
        Some(1)
    );
    assert_eq!(default_season(&[video("s", 0, 1, "B")], None), Some(0));
}

#[test]
fn episode_labels_and_picked_labels_use_special_for_season_zero() {
    let vs = [
        video("a", 1, 2, "Second"),
        video("s", 0, 3, "Bonus"),
        film("m", "A film"),
    ];
    let ep = &episodes_for_season(&vs, 1, None, None, None)[0];
    assert_eq!(
        (ep.id.as_str(), ep.label.as_str(), ep.title.as_str()),
        ("a", "S1E2", "2. Second")
    );
    assert_eq!(
        episodes_for_season(&vs, 0, None, None, None)[0].label,
        "SPECIAL 3"
    );
    assert_eq!(picked_label(&vs, "a"), Some("S1E2 Second".into()));
    assert_eq!(picked_label(&vs, "s"), Some("SPECIAL 3 Bonus".into()));
    assert_eq!(picked_label(&vs, "m"), Some("A film".into()));
    assert_eq!(picked_label(&vs, "gone"), None);
}

#[test]
fn previous_video_steps_across_numbered_seasons_and_stops_at_s1e1() {
    let now = dt(2026, 6, 1);
    let vs = [
        video_released("s1e1", 1, 1, "Pilot", dt(2025, 1, 1)),
        video_released("s1e2", 1, 2, "Second", dt(2025, 1, 8)),
        video_released("s2e1", 2, 1, "Return", dt(2026, 1, 1)),
        video_released("s2e2", 2, 2, "Follow-up", dt(2026, 1, 8)),
    ];

    assert_eq!(previous_video(&vs, "s1e1", &now), None);
    assert_eq!(
        previous_video(&vs, "s1e2", &now).map(|v| v.id.as_str()),
        Some("s1e1")
    );
    assert_eq!(
        previous_video(&vs, "s2e1", &now).map(|v| v.id.as_str()),
        Some("s1e2")
    );
    assert_eq!(
        previous_video(&vs, "s2e2", &now).map(|v| v.id.as_str()),
        Some("s2e1")
    );
    assert_eq!(previous_video(&vs, "unknown", &now), None);
}

#[test]
fn previous_video_skips_unreleased_episodes() {
    let now = dt(2026, 6, 1);
    let vs = [
        video_released("s1e1", 1, 1, "Pilot", dt(2025, 1, 1)),
        video_released("s1e2", 1, 2, "Delayed", dt(2027, 1, 1)),
        video_released("s2e1", 2, 1, "Return", dt(2026, 1, 1)),
        video_released("s2e2", 2, 2, "Future", dt(2026, 12, 1)),
        video_released("s2e3", 2, 3, "Out now", dt(2026, 5, 1)),
    ];

    // S2E1 skips unreleased S1E2 and lands on S1E1.
    assert_eq!(
        previous_video(&vs, "s2e1", &now).map(|v| v.id.as_str()),
        Some("s1e1")
    );
    // S2E3 skips unreleased S2E2 and lands on S2E1.
    assert_eq!(
        previous_video(&vs, "s2e3", &now).map(|v| v.id.as_str()),
        Some("s2e1")
    );
}

#[test]
fn previous_video_keeps_specials_separate_from_numbered_seasons() {
    let now = dt(2026, 6, 1);
    // Regular seasons followed by Specials (stremio-core default order).
    let regular_first = [
        video_released("s1e1", 1, 1, "Pilot", dt(2025, 1, 1)),
        video_released("s1e2", 1, 2, "Finale", dt(2025, 1, 8)),
        video_released("sp1", 0, 1, "Special One", dt(2025, 2, 1)),
        video_released("sp2", 0, 2, "Special Two", dt(2025, 3, 1)),
    ];
    assert_eq!(previous_video(&regular_first, "sp1", &now), None);
    assert_eq!(
        previous_video(&regular_first, "sp2", &now).map(|v| v.id.as_str()),
        Some("sp1")
    );

    // Specials placed before Season 1 still must not leak into S1E1.
    let specials_first = [
        video_released("sp1", 0, 1, "Special One", dt(2025, 1, 1)),
        video_released("s1e1", 1, 1, "Pilot", dt(2025, 2, 1)),
    ];
    assert_eq!(previous_video(&specials_first, "s1e1", &now), None);
}

#[test]
fn previous_video_returns_none_for_films() {
    let now = dt(2026, 6, 1);
    let vs = [film("tt1", "A Movie")];
    assert_eq!(previous_video(&vs, "tt1", &now), None);
}
