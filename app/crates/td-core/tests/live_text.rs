use serde_json::Value;
use td_core::live::{fit_text, format_number, format_time_left};

#[test]
fn fit_text_turns_every_shared_vector_into_its_output() {
    let vectors: Value =
        serde_json::from_str(include_str!("../../../../schema/live/text-vectors.json")).unwrap();
    let cases = vectors["cases"].as_array().unwrap();
    for kind in ["clean", "fold", "cut"] {
        assert!(cases.iter().any(|case| case["kind"] == kind), "{kind}");
    }
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let max = usize::try_from(case["max_bytes"].as_u64().unwrap()).unwrap();
        let fitted = fit_text(case["input"].as_str().unwrap(), max);
        assert_eq!(fitted, case["output"].as_str().unwrap(), "{name}");
        assert!(fitted.len() <= max, "{name}");
    }
}

#[test]
fn format_number_prints_every_shared_graph_vector() {
    let vectors: Value =
        serde_json::from_str(include_str!("../../../../schema/live/text-vectors.json")).unwrap();
    for case in vectors["graph_values"].as_array().unwrap() {
        let value = case[0].as_f64().unwrap();
        let unit = case[1].as_str().unwrap();
        let is_ceiling = case[2].as_bool().unwrap();
        assert_eq!(
            format_number(value, unit, is_ceiling),
            case[3].as_str().unwrap(),
            "{case}"
        );
    }
}

#[test]
fn format_time_left_prints_the_meter_caption() {
    for (seconds, caption) in [
        (0.0, "0 min left"),
        (1.0, "1 min left"),
        (18.0 * 60.0, "18 min left"),
        (3599.0, "59 min left"),
        (3600.0, "1 hr left"),
        (3.0 * 3600.0, "3 hr left"),
        (86399.0, "23 hr left"),
        (86400.0, "Resets in 1 day"),
        (4.0 * 86400.0, "Resets in 4 days"),
    ] {
        assert_eq!(format_time_left(seconds), caption);
    }
}
