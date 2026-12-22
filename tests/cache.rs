use std::collections::HashMap;
use truing::*;
#[derive(Default)]
struct Probe(usize);
impl Engine for Probe {
    fn infer(&mut self, _: &Rule, state: &str) -> Result<Verdict, String> {
        self.0 += 1;
        if state == "error" {
            Err("unavailable".into())
        } else {
            Ok(Verdict::Violation)
        }
    }
}
#[test]
fn replay_rebinds_lines_and_skips_model_preparation() {
    let mut cache = HashMap::new();
    let mut probe = Probe::default();
    let mut profile = Profile {
        model_sha256: [1; 32],
        revision: "cpu",
    };
    let mut rule = Rule {
        id: "tone".into(),
        semantics: "plain".into(),
    };
    let slice = |line, state: &str| Slice {
        path: "demo.md".into(),
        line,
        state: state.into(),
    };
    for (line, text, hit) in [
        (1, "A", false),
        (2, "B", false),
        (1, "A", true),
        (2, "C", false),
        (1, "new", false),
        (2, "A", true),
        (3, "C", true),
    ] {
        let item = profile
            .check(&rule, slice(line, text), &mut cache, &mut probe)
            .unwrap();
        assert_eq!(
            (item.cached, item.slice.line, item.verdict),
            (hit, line, Verdict::Violation)
        );
    }
    assert_eq!(probe.0, 4);
    for change in 0..3 {
        match change {
            0 => rule.semantics.push('!'),
            1 => profile.model_sha256[0] = 2,
            _ => profile.revision = "new",
        }
        assert!(
            !profile
                .check(&rule, slice(1, "A"), &mut cache, &mut probe)
                .unwrap()
                .cached
        );
    }
    for _ in 0..2 {
        assert!(
            profile
                .check(&rule, slice(1, "error"), &mut cache, &mut probe)
                .is_err()
        );
    }
    assert_eq!(probe.0, 9);
}
