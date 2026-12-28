//! Release-mode performance validation for the React adapter against the
//! prelude component path. Ignored by default; run with:
//!
//! ```sh
//! cargo test --release -p korvid --test performance -- --ignored --nocapture
//! ```

use std::path::PathBuf;
use std::time::{Duration, Instant};

use korvid::{Bundle, Headless};
use serde_json::Value;

const VANILLA_APP: &str = r#"
import { div, text, useState } from "korvid";

function App() {
  const [count, setCount] = useState(0);
  return div()
    .id("app")
    .flex()
    .flexCol()
    .child(text("Count: " + count))
    .child(div().id("increment").onClick(() => setCount((n) => n + 1)).child("Increment"));
}

export default async function main(app) {
  await app.openWindow({ title: "Bench", width: 480, height: 320 }, App);
}
"#;

const REACT_MAIN: &str = r#"
import { appElement, react } from "./vendor/app.js";

export default async function main(app) {
  await app.openWindow({ title: "Bench", width: 480, height: 320 }, react.component(appElement));
}
"#;

fn react_bundle() -> Result<Bundle, String> {
    let vendor_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("cli")
        .join("templates")
        .join("react")
        .join("src")
        .join("vendor")
        .join("app.js");
    let vendor =
        std::fs::read_to_string(&vendor_path).map_err(|error| format!("read {}: {error}", vendor_path.display()))?;
    Ok(Bundle::new("src/main.js")
        .add_source("src/main.js", REACT_MAIN)
        .add_source("src/vendor/app.js", vendor))
}

fn vanilla_bundle() -> Bundle {
    Bundle::new("src/main.js").add_source("src/main.js", VANILLA_APP)
}

fn find_id<'a>(value: &'a Value, id: &str) -> Option<&'a Value> {
    if value.get("id").and_then(Value::as_str) == Some(id) {
        return Some(value);
    }
    let children = value.get("children")?.as_array()?;
    children.iter().find_map(|child| find_id(child, id))
}

fn click_handler(tree: &str) -> Result<u64, String> {
    let value: Value = serde_json::from_str(tree).map_err(|error| format!("invalid tree JSON: {error}"))?;
    find_id(&value, "increment")
        .and_then(|node| node.get("events")?.get("click")?.as_u64())
        .ok_or_else(|| format!("no click handler on #increment: {tree}"))
}

struct Sample {
    launch: Duration,
    mount: Duration,
    update: Duration,
    idle_render: Duration,
}

fn measure(bundle: &Bundle, updates: usize, renders: usize) -> Result<Sample, String> {
    let start = Instant::now();
    let app = Headless::launch(bundle).map_err(|error| error.to_string())?;
    let launch = start.elapsed();
    let window = app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "benchmark app opened no window".to_owned())?;

    let start = Instant::now();
    let mut tree = app.render(window)?;
    let mount = start.elapsed();

    let start = Instant::now();
    for _ in 0..updates {
        let handler = click_handler(&tree)?;
        app.click(window, handler)?;
        tree = app.render(window)?;
    }
    let update = start.elapsed() / updates as u32;

    let start = Instant::now();
    for _ in 0..renders {
        tree = app.render(window)?;
    }
    let idle_render = start.elapsed() / renders as u32;
    let _ = tree;
    Ok(Sample {
        launch,
        mount,
        update,
        idle_render,
    })
}

fn average(samples: &[Sample]) -> [f64; 4] {
    let count = samples.len() as f64;
    let mut totals = [0.0; 4];
    for sample in samples {
        totals[0] += sample.launch.as_secs_f64() * 1000.0;
        totals[1] += sample.mount.as_secs_f64() * 1000.0;
        totals[2] += sample.update.as_secs_f64() * 1000.0;
        totals[3] += sample.idle_render.as_secs_f64() * 1000.0;
    }
    totals.map(|total| total / count)
}

#[test]
#[ignore = "performance benchmark; run explicitly in release"]
fn react_matches_prelude_runtime_costs() -> Result<(), String> {
    let iterations = 20;
    let updates = 100;
    let renders = 200;

    let mut react_samples = Vec::with_capacity(iterations);
    let mut vanilla_samples = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let react = react_bundle()?;
        react_samples.push(measure(&react, updates, renders)?);
        let vanilla = vanilla_bundle();
        vanilla_samples.push(measure(&vanilla, updates, renders)?);
    }

    let react = average(&react_samples);
    let vanilla = average(&vanilla_samples);
    println!("unit: milliseconds (average of {iterations} fresh apps, {updates} updates, {renders} idle renders)");
    println!("                   launch    mount   update  idle-render");
    println!(
        "prelude          {:>7.3}  {:>7.3}  {:>7.3}  {:>7.3}",
        vanilla[0], vanilla[1], vanilla[2], vanilla[3]
    );
    println!(
        "react            {:>7.3}  {:>7.3}  {:>7.3}  {:>7.3}",
        react[0], react[1], react[2], react[3]
    );
    println!(
        "react / prelude  {:>7.2}x  {:>7.2}x  {:>7.2}x  {:>7.2}x",
        react[0] / vanilla[0],
        react[1] / vanilla[1],
        react[2] / vanilla[2],
        react[3] / vanilla[3]
    );
    if react[1] > vanilla[1] * 50.0 || react[2] > vanilla[2] * 50.0 {
        return Err(format!(
            "react costs are unexpectedly large: mount {:.3}ms vs {:.3}ms, update {:.3}ms vs {:.3}ms",
            react[1], vanilla[1], react[2], vanilla[2]
        ));
    }
    Ok(())
}
