//! Synthetic host-owned page for accessibility and styling checks.
use linchpin_html::conversation::{self, Feedback, Model};

fn main() {
    let choices = [
        Feedback {
            label: "Helpful",
            value: "helpful",
            disabled: false,
        },
        Feedback {
            label: "Incomplete",
            value: "incomplete",
            disabled: true,
        },
    ];
    let models = [
        Model {
            value: "demo",
            label: "Demo model",
            disabled: false,
        },
        Model {
            value: "closed",
            label: "Unavailable model",
            disabled: true,
        },
    ];
    let body = conversation::utterance("Guide", "Inspect the seal. [1]")
        + &conversation::citation("Open source 1", "action", "source-1", false)
        + &conversation::artifact("Draft", "Inspect the seal.\n<script>literal</script>")
        + &conversation::generation("Generating", "Working")
        + &conversation::composer("question", "Question", "", 1000, 3)
        + &conversation::model_selector(
            "model",
            "Model",
            "Choose a model",
            &models,
            Some("demo"),
            false,
        )
        + &conversation::action("Stop", "action", "stop", false)
        + &conversation::action("Retry", "action", "retry", true)
        + &conversation::feedback("Rate this answer", "feedback", &choices);
    println!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Example conversation</title></head><body><main><h1>Manual assistant</h1><form method=\"post\">{body}</form></main></body></html>"
    );
}
