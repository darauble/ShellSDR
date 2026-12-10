//! 2G ALE, MIL-STD-188-141B appendix A (spec 60): the Golay code, the word
//! and its FEC, and a modulator for test signals. The receiver, the calls,
//! the records and the lists follow in the next steps of 60.9.

pub mod call;
pub mod golay;
pub mod lists;
pub mod modem;
pub mod prefix;
pub mod record;
pub mod regulars;
pub mod rx;
pub mod service;
pub mod tx;
pub mod word;

/// The built-in seed of the network lists (spec 60.5), written into the
/// lists folder on first use (step 4): the network's file name and text.
pub const SEED: [(&str, &str); 2] = [
    ("hfgcs.json", include_str!("data/hfgcs.json")),
    ("hflink.json", include_str!("data/hflink.json")),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_seed_lists_are_whole() {
        for (file, text) in SEED {
            let v: serde_json::Value = serde_json::from_str(text).expect(file);
            assert!(v["name"].is_string() && v["source"].is_string(), "{file}");
            let ch = v["channels"].as_array().expect("channels");
            assert!(!ch.is_empty(), "{file}");
            assert!(
                ch.iter()
                    .all(|c| c["khz"].as_f64().is_some_and(|k| k > 400.0))
            );
            for s in v["stations"].as_array().expect("stations") {
                let a = s["address"].as_str().expect("address");
                assert!(!a.is_empty() && a.bytes().all(word::is_basic38), "{a}");
            }
        }
    }
}
