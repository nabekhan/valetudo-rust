//! Local ELIZA dialogue rules and session memory.

use regex_lite::{Captures, Regex};
use serde::Deserialize;
use std::{collections::HashMap, sync::LazyLock};

fn expression(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid bundled dialogue pattern")
}

pub fn bird(text: &str) -> bool {
    static BIRD: LazyLock<Regex> = LazyLock::new(|| expression("(?i)woodcock|pe{2,}nt"));
    BIRD.is_match(text)
}

type Answers = (String, Vec<String>);
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Script {
    eliza_initials: Vec<String>,
    eliza_finals: Vec<String>,
    eliza_quits: Vec<String>,
    eliza_pres: Vec<String>,
    eliza_posts: Vec<String>,
    eliza_synons: HashMap<String, Vec<String>>,
    eliza_keywords: Vec<(String, i32, Vec<Answers>)>,
    badwords: Vec<String>,
}

struct Words {
    pattern: Regex,
    replacements: HashMap<String, String>,
}
impl Words {
    fn new(pairs: Vec<String>) -> Self {
        let pattern = expression(&format!(
            r"\b({})\b",
            pairs
                .iter()
                .step_by(2)
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("|")
        ));
        let replacements = pairs
            .as_chunks::<2>()
            .0
            .iter()
            .cloned()
            .map(|[k, v]| (k, v))
            .collect();
        Self {
            pattern,
            replacements,
        }
    }
    fn apply(&self, s: &str) -> String {
        self.pattern
            .replace_all(s, |m: &Captures| self.replacements[&m[0]].as_str())
            .into_owned()
    }
}

struct Rule {
    pattern: Regex,
    remember: bool,
    answers: Vec<String>,
    previous: Option<usize>,
}

impl Rule {
    fn new((source, answers): Answers, synonyms: &HashMap<String, Vec<String>>) -> Self {
        // Wildcards and synonym sets both contribute numbered captures.
        let pieces = source
            .trim_start_matches('$')
            .split('*')
            .map(|piece| {
                let mut phrase = piece
                    .split_whitespace()
                    .map(|word| {
                        if let Some(group) = word.strip_prefix('@') {
                            format!("({group}|{})", synonyms[group].join("|"))
                        } else {
                            word.to_owned()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(r"\s+");
                if !phrase.is_empty() {
                    if !phrase.starts_with('(') {
                        phrase.insert_str(0, r"\b");
                    }
                    phrase.push_str(r"\b");
                }
                phrase
            })
            .collect::<Vec<_>>();
        Self {
            pattern: expression(&pieces.join(r"\s*(.*)\s*")),
            remember: source.starts_with('$'),
            answers,
            previous: None,
        }
    }
    fn choose(&mut self, draw: f64) -> &str {
        let mut index = (draw * self.answers.len() as f64) as usize;
        if self.previous == Some(index) {
            index += 1;
        }
        self.previous = (index < self.answers.len()).then_some(index);
        &self.answers[self.previous.unwrap_or(0)]
    }
}

struct Keyword {
    name: String,
    pattern: Regex,
    rules: Vec<Rule>,
}
pub struct Bot {
    random: fn() -> f64,
    greetings: Vec<String>,
    endings: Vec<String>,
    quits: Vec<String>,
    pre: Words,
    post: Words,
    keywords: Vec<Keyword>,
    filter: Regex,
    memory: Vec<String>,
}

impl Bot {
    pub fn new(random: fn() -> f64) -> Self {
        let script: Script =
            serde_json::from_str(include_str!("web/copy/eliza.json")).expect("bundled ELIZA rules");
        let keywords = script
            .eliza_keywords
            .into_iter()
            .map(|(name, _, rules)| Keyword {
                pattern: expression(&format!(r"\b{name}\b")),
                name,
                rules: rules
                    .into_iter()
                    .map(|r| Rule::new(r, &script.eliza_synons))
                    .collect(),
            })
            .collect();
        Self {
            random,
            greetings: script.eliza_initials,
            endings: script.eliza_finals,
            quits: script.eliza_quits,
            pre: Words::new(script.eliza_pres),
            post: Words::new(script.eliza_posts),
            keywords,
            filter: expression(&format!(r"(?i)\b({})\b", script.badwords.join("|"))),
            memory: Vec::new(),
        }
    }
    pub fn filter(&self, s: &str) -> String {
        self.filter.replace_all(s, "bobba").into_owned()
    }
    fn draw(&self, len: usize) -> usize {
        ((self.random)() * len as f64) as usize
    }
    pub fn initial(&self) -> &str {
        &self.greetings[self.draw(self.greetings.len())]
    }
    pub fn reset(&mut self) {
        self.memory.clear();
        for key in &mut self.keywords {
            for rule in &mut key.rules {
                rule.previous = None;
            }
        }
    }
    fn clean(s: &str) -> String {
        static CLEAN: LazyLock<Vec<(Regex, &str, usize)>> = LazyLock::new(|| {
            [
                (r"\s{2,}", " ", 0),
                (r"\s+\.", ".", 0),
                (" old old", " old", 0),
                (r"\bthey were( not)? me\b", "it was$1 me", 0),
                (r"\bthey are( not)? me\b", "it is$1 me", 0),
                (r"Are they( always)? me\b", "it is$1 me", 1),
                (
                    r"\bthat your( own)? (\w+)( now)? \?",
                    "that you have your$1 $2 ?",
                    1,
                ),
                (r"\bI to have (\w+)", "I have $1", 1),
                (
                    r"Earlier you said your( own)? (\w+)( now)?\.",
                    "Earlier you talked about your $2.",
                    1,
                ),
            ]
            .into_iter()
            .map(|(p, r, n)| (expression(p), r, n))
            .collect()
        });
        let mut result = s.to_owned();
        for (pattern, replacement, count) in CLEAN.iter() {
            if let std::borrow::Cow::Owned(next) = pattern.replacen(&result, *count, *replacement) {
                result = next;
            }
        }
        if let Some(first) = result.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        result
    }
    fn execute(&mut self, key: usize, sentence: &str, depth: usize) -> Option<String> {
        static SLOT: LazyLock<Regex> = LazyLock::new(|| expression(r"\(([0-9]+)\)"));
        if depth > self.keywords.len() {
            return None;
        }
        for rule in &mut self.keywords[key].rules {
            let Some(captures) = rule.pattern.captures(sentence) else {
                continue;
            };
            let remember = rule.remember;
            let answer = rule.choose((self.random)());
            if let Some(name) = answer.strip_prefix("goto ") {
                let name = name.to_owned();
                let next = self.keywords.iter().position(|k| k.name == name)?;
                return self.execute(next, sentence, depth + 1);
            }
            let expanded = SLOT.replace_all(answer, |m: &Captures| {
                let index = m[1].parse::<usize>().expect("numbered capture");
                self.post.apply(&captures[index])
            });
            let reply = Self::clean(&expanded);
            if !remember {
                return Some(reply);
            }
            if self.memory.len() == 20 {
                self.memory.remove(0);
            }
            self.memory.push(reply);
        }
        None
    }
    pub fn reply(&mut self, text: &str) -> (String, bool) {
        static SPLIT: LazyLock<Regex> = LazyLock::new(|| expression(r"\s+-+\s+|[,.?!;]+|\bbut\b"));
        let text = text.trim().replace('\n', " ").to_lowercase();
        for part in SPLIT.split(&text).map(str::trim).filter(|s| !s.is_empty()) {
            if self.quits.iter().any(|s| s == part) {
                return (self.endings[self.draw(self.endings.len())].clone(), true);
            }
            let sentence = self.pre.apply(part);
            for i in 0..self.keywords.len() {
                if self.keywords[i].pattern.is_match(&sentence)
                    && let Some(reply) = self.execute(i, &sentence, 0)
                {
                    return (reply, false);
                }
            }
        }
        if !self.memory.is_empty() {
            let index = self.draw(self.memory.len());
            return (self.memory.remove(index), false);
        }
        let fallback = self
            .keywords
            .iter()
            .position(|k| k.name == "xnone")
            .expect("fallback rule");
        (
            self.execute(fallback, " ", 0)
                .unwrap_or_else(|| "I am at a loss for words.".into()),
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_matches_eliza_as_promised_with_zero_random_draws() {
        let mut bot = Bot::new(|| 0.0);
        for (question, answer) in [
            ("hello", "How do you do. Please state your problem."),
            ("hello", "Hi. What seems to be your problem ?"),
            ("my sister is old", "Tell me more about your family."),
            (
                "other",
                "Does that have anything to do with the fact that your sister is old ?",
            ),
            ("I am happy", "How have I helped you to be happy ?"),
            ("machines", "Do computers worry you ?"),
            ("I need you", "What would it mean to you if you got I ?"),
            ("my dog", "Your dog ?"),
            ("unknown", "Lets discuss further why your dog."),
            ("you are my friend", "Why do you say your friend ?"),
            ("bye", "Goodbye.  It was nice talking to you."),
        ] {
            assert_eq!(
                bot.reply(question),
                (answer.to_owned(), question == "bye"),
                "{question}"
            );
        }
        bot.reset();
        assert_eq!(
            bot.reply("hello").0,
            "How do you do. Please state your problem."
        );
        assert!(!bot.initial().is_empty());
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn compare_original_dialogues() {
        let reference = std::process::Command::new("node")
            .arg("tests/eliza-reference.mjs")
            .output()
            .unwrap();
        assert!(
            reference.status.success(),
            "{}",
            String::from_utf8_lossy(&reference.stderr)
        );
        let dialogues: [Vec<(String, String, bool)>; 3] =
            serde_json::from_slice(&reference.stdout).unwrap();
        let draws: [fn() -> f64; 3] = [|| 0., || 0.5, || 0.999];
        for (draw, cases) in draws.into_iter().zip(dialogues) {
            let mut bot = Bot::new(draw);
            for (question, answer, finished) in cases {
                assert_eq!(
                    bot.reply(&question),
                    (answer, finished),
                    "draw {} question {question:?}",
                    draw()
                );
                if finished {
                    bot.reset();
                }
            }
        }
    }

    #[test]
    fn filtering_and_special_messages() {
        let bot = Bot::new(|| 0.5);
        assert_eq!(
            bot.filter("REGULATION regulations _regulation human rights"),
            "bobba regulations _regulation bobba"
        );
        for word in ["WoodCock", "peent", "a PEEEENT!"] {
            assert!(bird(word));
        }
        assert!(!bird("pent"));
        assert_eq!(
            Bot::clean("Earlier you said your own dog now."),
            "Earlier you talked about your dog."
        );
        assert_eq!(Bot::clean("they were not me."), "It was not me.");
    }
}
