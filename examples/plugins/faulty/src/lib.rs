//! `FAULTY`: a ShellSDR test plugin that fails where its settings say
//! (`fail`: `none`, `create`, `process`, `plan`), so ShellSDR's tests can
//! check that a failing plugin is disabled and ShellSDR keeps running
//! (SPECIFICATION.md 47.12). Not for use.

use shellsdr_plugin::serde_json::json;
use shellsdr_plugin::{
    Block, ChannelWant, Describe, Facts, Grant, Native, Plan, Plugin, Proc, Settings, Tuning,
    export_plugin,
};

pub const FAIL: &str = "fail";

fn fail(s: &Settings) -> &str {
    s.get(FAIL).and_then(|v| v.as_str()).unwrap_or("none")
}

pub struct Faulty;

impl Plugin for Faulty {
    const ID: &'static str = "FAULTY";
    type Proc = FaultyProc;
    type Service = shellsdr_plugin::NoService;

    fn describe() -> Describe {
        Describe {
            name: "Faulty (test plugin)".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            schema: vec![json!({"key": FAIL, "label": "Fail in", "kind": "choice",
                "default": "none", "options": [
                    {"value": "none", "label": "nothing"},
                    {"value": "create", "label": "create"},
                    {"value": "process", "label": "process"},
                    {"value": "plan", "label": "plan"}]})],
            native: Native::Audio,
            token: "faulty".into(),
            ..Describe::default()
        }
    }

    fn facts(_: &Settings) -> Facts {
        Facts {
            bandwidth_hz: 1000.0,
            snap_hz: 0,
            mode_label: "FAULTY".into(),
            summary: "FAULTY".into(),
            min_baseband_hz: 8000.0,
            native_always_on: false,
        }
    }

    fn plan(s: &Settings, at: &Tuning) -> Plan {
        if fail(s) == "plan" {
            panic!("plan failed on purpose");
        }
        Plan {
            stereo: false,
            channels: vec![ChannelWant::new("c", at.vfo_hz, 8000.0, 1000.0)],
            wideband: false,
            audio: true,
        }
    }

    fn create_proc(s: &Settings, _: &Grant) -> Result<FaultyProc, String> {
        match fail(s) {
            "create" => Err("create failed on purpose".into()),
            f => Ok(FaultyProc {
                panic: f == "process",
            }),
        }
    }
}

pub struct FaultyProc {
    panic: bool,
}

impl Proc for FaultyProc {
    fn process(&mut self, blocks: &[Block<'_>], audio: &mut Vec<f32>) {
        if self.panic {
            let v: Vec<u8> = Vec::new();
            let _ = v[blocks.len() + 3]; // index out of bounds
        }
        if let Some(b) = blocks.first() {
            audio.extend(std::iter::repeat_n(0.25, b.iq.len()));
        }
    }
}

export_plugin!(Faulty);
