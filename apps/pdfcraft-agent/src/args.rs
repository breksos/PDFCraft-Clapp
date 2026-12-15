//! A command's arguments: words, `--name value` options and `--all`.

use std::collections::{HashMap, VecDeque};

use serde_json::{Value, json};

/// Options without a value.
const FLAGS: &[&str] = &["all"];
const OPTIONS: &[&str] = &["doc", "dpi", "out", "color", "note", "at", "author"];

#[derive(Default)]
pub struct Args {
    words: VecDeque<String>,
    options: HashMap<String, String>,
    pub help: bool,
}

impl Args {
    pub fn parse(mut argv: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut args = Self::default();
        while let Some(arg) = argv.next() {
            if arg == "--" {
                args.words.extend(argv);
                break;
            }
            if matches!(arg.as_str(), "-h" | "--help") {
                args.help = true;
                continue;
            }
            let Some(option) = arg.strip_prefix("--") else {
                args.words.push_back(arg);
                continue;
            };
            let (name, value) = match option.split_once('=') {
                Some((name, value)) => (name, Some(value.to_string())),
                None => (option, None),
            };
            let value = if FLAGS.contains(&name) {
                String::new()
            } else if OPTIONS.contains(&name) {
                value.or_else(|| argv.next()).ok_or_else(|| format!("--{name} needs a value"))?
            } else {
                return Err(format!("unknown option --{name} (put `--` before text that starts with --)"));
            };
            args.options.insert(name.into(), value);
        }
        Ok(args)
    }

    /// The next word, which has to be there: `what` it is.
    pub fn next(&mut self, what: &str) -> Result<String, String> {
        self.next_if_any().ok_or_else(|| format!("missing {what}"))
    }

    pub fn next_if_any(&mut self) -> Option<String> {
        self.words.pop_front()
    }

    pub fn option(&mut self, name: &str) -> Option<String> {
        self.options.remove(name)
    }

    pub fn flag(&mut self, name: &str) -> bool {
        self.options.remove(name).is_some()
    }

    pub fn number(&mut self, name: &str) -> Result<Option<u64>, String> {
        self.option(name).map(|value| value.parse().map_err(|_| format!("--{name} {value:?} is not a number"))).transpose()
    }

    /// Nothing may be left over: an argument that does nothing is a mistake to hear about.
    pub fn finish(&self) -> Result<(), String> {
        if let Some(word) = self.words.front() {
            return Err(format!("{word:?} is one argument too many (put text with spaces in quotes)"));
        }
        match self.options.keys().next() {
            Some(name) => Err(format!("--{name} has no meaning here")),
            None => Ok(()),
        }
    }
}

/// `value` as the schema `property` wants it: text where text is meant, else JSON when it is that.
pub fn typed(property: &Value, value: &str) -> Value {
    if property["type"] == "string" {
        return json!(value);
    }
    serde_json::from_str(value).unwrap_or_else(|_| json!(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, String> {
        Args::parse(args.iter().map(ToString::to_string))
    }

    #[test]
    fn options_may_stand_anywhere_and_leftovers_are_refused() {
        let mut args = parse(&["2", "--all", "Total due", "--color", "red"]).unwrap();
        assert_eq!(args.next("page"), Ok("2".into()));
        assert_eq!(args.next("text"), Ok("Total due".into()));
        assert!(args.finish().is_err(), "nobody asked for the colour yet");
        assert!(args.flag("all"));
        assert_eq!(args.option("color"), Some("red".into()));
        assert!(args.finish().is_ok());
        assert!(parse(&["--colour", "red"]).is_err());
        assert!(parse(&["--color"]).is_err());
    }

    #[test]
    fn text_that_looks_like_a_number_stays_text() {
        assert_eq!(typed(&json!({ "type": "string" }), "007"), json!("007"));
        assert_eq!(typed(&json!({ "type": "integer" }), "7"), json!(7));
    }
}
