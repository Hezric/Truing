//! One line per synthetic state. Only misses cross the model boundary.
use std::collections::HashMap;
use std::io::{self, Write};
use truing::*;

struct Bridge;
impl Engine for Bridge {
    fn infer(&mut self, _: &Rule, _: &str) -> Result<Verdict, String> {
        println!("infer");
        io::stdout().flush().unwrap();
        let mut reply = String::new();
        io::stdin().read_line(&mut reply).unwrap();
        match reply.trim() {
            "rain" => Ok(Verdict::Violation),
            "sun" => Ok(Verdict::Pass),
            _ => Err("unexpected answer".into()),
        }
    }
}
fn main() {
    let digest = std::env::var("MODEL_SHA").unwrap();
    let profile = Profile {
        model_sha256: std::array::from_fn(|i| {
            u8::from_str_radix(&digest[2 * i..2 * i + 2], 16).unwrap()
        }),
        revision: "b13537-cpu-v1",
    };
    let rule = Rule {
        id: "weather".into(),
        semantics: std::env::var("QUESTION").unwrap(),
    };
    let mut results = HashMap::new();
    loop {
        let mut text = String::new();
        if io::stdin().read_line(&mut text).unwrap() == 0 {
            break;
        }
        let (line, state) = text.trim_end().split_once(' ').unwrap();
        let slice = Slice {
            path: "forecast.txt".into(),
            line: line.parse().unwrap(),
            state: state.into(),
        };
        let f = profile
            .check(&rule, slice, &mut results, &mut Bridge)
            .unwrap();
        println!("{} {:?} {}", f.slice.line, f.verdict, f.cached);
        io::stdout().flush().unwrap();
    }
}
