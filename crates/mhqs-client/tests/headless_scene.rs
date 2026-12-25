// SPDX-License-Identifier: Apache-2.0
//! End-to-end headless tests: world rendering, full cooking loop, three camera
//! views, quality degradation and deterministic replay. Tests skip (with a
//! note) when no graphics adapter is available on the host.

use mhqs_client::{HeadlessSession, SessionConfig, ViewMode};
use mhqs_testkit::{artifact_dir, ImageStats};

const FULL_LOOP: &str = "\
select cabbage
move_to -4.9 -4.4
interact
select chicken
interact
move_to -3.6 -1.5
interact
wait 2.0
move_to 0.0 -3.3
interact
wait 2.5
move_to 3.3 -0.2
interact
move_to 0.0 5.4
interact
move_to 0.0 5.7
interact
interact
state
";

fn root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn open_session(view: Option<ViewMode>, quality: Option<&str>) -> Option<HeadlessSession> {
    let config = SessionConfig {
        root: root(),
        width: 960,
        height: 540,
        shadow_resolution: 512,
        view,
        quality: quality.map(str::to_string),
        audio_device: false,
        backends: wgpu::Backends::all(),
        ..Default::default()
    };
    match HeadlessSession::new(config) {
        Ok(session) => Some(session),
        Err(err) => {
            let text = err.to_string();
            if text.contains("no suitable graphics adapter")
                || text.contains("failed to create wgpu device")
            {
                eprintln!("skipping GPU integration test: {text}");
                None
            } else {
                panic!("failed to create headless session: {err}");
            }
        }
    }
}

fn frame_stats(session: &mut HeadlessSession) -> ImageStats {
    session.render_frame().expect("render frame");
    let rgba = session.renderer.capture_rgba8().expect("capture frame");
    let (w, h) = session.renderer.size();
    ImageStats::from_rgba8(&rgba, w, h).expect("frame stats")
}

#[test]
fn full_cooking_loop_across_three_views() {
    let Some(mut session) = open_session(None, Some("medium")) else {
        return;
    };

    // World renders with real tonal variation before any interaction.
    let initial = frame_stats(&mut session);
    assert!(
        initial.is_non_blank(80.0),
        "initial frame looks blank: {initial:?}"
    );
    assert!(
        initial.max_luma > 150,
        "expected bright highlights: {initial:?}"
    );

    // Run the complete loop: pick -> chop -> wok -> plate -> serve -> sit -> toast.
    let results = session.run_script(FULL_LOOP).expect("script");
    let state = results
        .last()
        .and_then(|r| r.get("state"))
        .expect("state output");
    assert_eq!(state["tick"], session.sim.tick);
    let recipe = &state["recipe"];
    let name = recipe["name"].as_str().unwrap();
    assert!(name.ends_with("清炖"), "unexpected recipe name: {name}");
    let ingredients: Vec<&str> = recipe["ingredients"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(ingredients, vec!["cabbage", "chicken"]);
    let description = recipe["description"].as_str().unwrap();
    assert!(!description.chars().any(|c| c.is_ascii_digit()));
    assert_eq!(state["served"][0]["table"], "table_1");
    assert_eq!(state["served"][0]["name"], name);
    // Sounds fire on chop / sizzle / serve / clink during the loop.
    let played: Vec<&str> = state["audio"]["played"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    for expected in ["chop", "sizzle", "serve", "clink"] {
        assert!(
            played.contains(&expected),
            "missing sound `{expected}` in {played:?}"
        );
    }
    // Sitting happened during the loop and produced a toast message in the log.
    assert!(
        session.sim.log.iter().any(|line| line.contains("落座")),
        "log: {:?}",
        session.sim.log
    );
    assert!(
        session.sim.log.iter().any(|line| line.contains("举杯")),
        "log: {:?}",
        session.sim.log
    );

    // Three views each render distinct non-blank frames.
    let dir = artifact_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let mut signatures = Vec::new();
    for (view, name) in [
        (ViewMode::ThirdPerson, "it_third_person.png"),
        (ViewMode::FirstPerson, "it_first_person.png"),
        (ViewMode::TopDown, "it_top_down.png"),
    ] {
        session.set_view(view);
        if view == ViewMode::TopDown {
            session.orbit(30.0);
            session.zoom(0.9);
        }
        let stats = frame_stats(&mut session);
        assert!(stats.is_non_blank(60.0), "{name} looks blank: {stats:?}");
        let path = dir.join(name);
        session.screenshot(&path).expect("screenshot");
        assert!(path.exists(), "screenshot not written: {}", path.display());
        let rgba = session.renderer.capture_rgba8().unwrap();
        signatures.push((name, rgba));
    }
    // First-person hides the chef body; at least one pair of views must differ
    // significantly.
    let a = &signatures[0].1;
    let b = &signatures[1].1;
    let diff = mhqs_testkit::DiffReport::between(a, b).expect("diff");
    assert!(diff.mean_abs_diff > 2.0, "views should differ: {diff:?}");
}

#[test]
fn quality_switching_and_deterministic_replay() {
    let Some(mut session) = open_session(Some(ViewMode::ThirdPerson), Some("medium")) else {
        return;
    };
    let medium = frame_stats(&mut session);
    session.set_quality("low").unwrap();
    let low = frame_stats(&mut session);
    session.set_quality("high").unwrap();
    let high = frame_stats(&mut session);
    // Every tier renders content; at least two tiers differ in pixels.
    assert!(medium.is_non_blank(50.0) && low.is_non_blank(50.0) && high.is_non_blank(50.0));
    assert!(
        (medium.mean_luma - low.mean_luma).abs() > 0.5
            || (medium.mean_luma - high.mean_luma).abs() > 0.5
            || (low.mean_luma - high.mean_luma).abs() > 0.5,
        "quality tiers should visibly differ: low={low:?} medium={medium:?} high={high:?}"
    );
    assert!(session.set_quality("ultra").is_err());
    session.set_quality("low").unwrap();
    assert_eq!(session.quality_name, "low");

    // Deterministic replay: two fresh sessions running the same short script
    // produce identical state fingerprints.
    let script =
        "select chicken; move_to -4.9 -4.4; interact; move_to -3.6 -1.5; interact; wait 1.0";
    let Some(mut a) = open_session(Some(ViewMode::ThirdPerson), Some("low")) else {
        return;
    };
    let Some(mut b) = open_session(Some(ViewMode::ThirdPerson), Some("low")) else {
        return;
    };
    let out_a = a.run_script(script).unwrap();
    let out_b = b.run_script(script).unwrap();
    assert_eq!(out_a, out_b);
    assert_eq!(a.sim.state_fingerprint(), b.sim.state_fingerprint());
    assert_eq!(a.summary(), b.summary());
}
