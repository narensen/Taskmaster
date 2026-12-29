//! Give a bot to a friend as one link. The whole bot is in the part of the link after `#`, which a
//! browser never sends to a server, so no server is needed and none sees it.
//!
//! Only what makes the bot itself goes along: its look, its job and what it was shown. No engine, no
//! accounts, no memory, no chats, no files. What reads like personal details is pointed out first.
//! A bot that comes in is a stranger's text: it is shown whole before it is added, it is cut to size,
//! and it gets no connection and no permission from the link.

use anyhow::{Context, Result, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};

use crate::bots::{Bot, BotColorsPatch, BotUpsert};
use crate::recipes::{Input, Recipe};

/// The project's own page says what Taskmaster is to a friend who does not have it yet.
const PAGE: &str = "https://github.com/narensen/Taskmaster#bot=";
const MAX_LINK: usize = 48 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Skill {
    pub name: String,
    pub steps: Vec<String>,
    /// Names only: the examples were the person's own.
    pub inputs: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Shared {
    v: u32,
    pub name: String,
    pub tagline: String,
    pub instructions: String,
    pub greeting: String,
    pub shape: String,
    pub color: String,
    pub starters: Vec<String>,
    pub can: Vec<String>,
    pub shown: Vec<Skill>,
}

fn cut(text: &str, max: usize) -> String {
    text.trim().chars().filter(|c| !c.is_control() || *c == '\n').take(max).collect()
}

fn is_color(c: &str) -> bool {
    c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|c| c.is_ascii_hexdigit())
}

impl Shared {
    pub fn of(bot: &Bot, recipes: &[Recipe]) -> Self {
        let clean = |text: &str| crate::redact::redact(text).into_owned();
        Self {
            v: 1,
            name: bot.name.clone(),
            tagline: clean(&bot.tagline),
            instructions: clean(&bot.instructions),
            greeting: clean(&bot.greeting),
            shape: bot.model_3d.clone(),
            color: bot.colors.primary.clone(),
            starters: bot.starters.iter().map(|s| clean(s)).collect(),
            can: bot.capabilities.clone(),
            shown: recipes
                .iter()
                .map(|r| Skill { name: clean(&r.name), steps: r.steps.iter().map(|s| clean(s)).collect(), inputs: r.inputs.iter().map(|i| i.name.clone()).collect() })
                .collect(),
        }
        .fit()
    }

    fn fit(mut self) -> Self {
        self.v = 1;
        self.name = cut(&self.name, 60);
        self.tagline = cut(&self.tagline, 120);
        self.instructions = cut(&self.instructions, 4000);
        self.greeting = cut(&self.greeting, 240);
        self.shape = cut(&self.shape, 24);
        if !is_color(&self.color) {
            self.color = "#2563EB".into();
        }
        self.starters = self.starters.iter().map(|s| cut(s, 200)).filter(|s| !s.is_empty()).take(6).collect();
        self.can = crate::bots::normalize_capabilities(&self.can);
        self.shown = self
            .shown
            .into_iter()
            .take(20)
            .map(|s| Skill {
                name: cut(&s.name, 60),
                steps: s.steps.iter().map(|t| cut(t, 700)).filter(|t| !t.is_empty()).take(40).collect(),
                inputs: s.inputs.iter().map(|t| cut(t, 50)).filter(|t| !t.is_empty()).take(8).collect(),
            })
            .filter(|s| !s.name.is_empty() && !s.steps.is_empty())
            .collect();
        self
    }

    pub fn link(&self) -> Result<String> {
        let code = URL_SAFE_NO_PAD.encode(serde_json::to_vec(self)?);
        ensure!(code.len() <= MAX_LINK, "This bot is too long for a link. Leave out some of what it was shown.");
        Ok(format!("{PAGE}{code}"))
    }

    /// The link, or only the part after `#bot=`.
    pub fn read(link: &str) -> Result<Self> {
        let code = link.trim().rsplit_once("#bot=").map_or(link.trim(), |(_, code)| code);
        ensure!(!code.is_empty() && code.len() <= MAX_LINK, "This is not a link to a bot.");
        let bytes = URL_SAFE_NO_PAD.decode(code.trim_end_matches('=')).ok().context("This is not a link to a bot, or a part of it is missing.")?;
        let shared: Self = serde_json::from_slice(&bytes).ok().context("This is not a link to a bot, or a part of it is missing.")?;
        ensure!(shared.v == 1, "This bot comes from a newer Taskmaster. Update yours first.");
        let shared = shared.fit();
        ensure!(!shared.name.is_empty(), "This bot has no name.");
        Ok(shared)
    }

    /// Lines that look like they are about a person, for that person to look at before it is sent.
    pub fn personal(&self) -> Vec<String> {
        let steps = self.shown.iter().flat_map(|s| s.steps.iter().chain([&s.name]));
        let all = self.instructions.split('\n').flat_map(|l| l.split(". ")).map(str::to_string).chain(self.starters.iter().cloned()).chain([self.tagline.clone(), self.greeting.clone()]).chain(steps.cloned());
        all.filter(|line| looks_personal(line)).map(|l| cut(&l, 160)).take(12).collect()
    }

    pub fn into_bot(self) -> (BotUpsert, Vec<Recipe>) {
        let recipes = self
            .shown
            .into_iter()
            .map(|s| Recipe { name: s.name, steps: s.steps, inputs: s.inputs.into_iter().map(|name| Input { name, example: String::new() }).collect(), ..Default::default() })
            .collect();
        let color = Some(self.color);
        let bot = BotUpsert {
            name: Some(self.name),
            tagline: Some(self.tagline),
            greeting: Some(self.greeting),
            instructions: Some(self.instructions),
            model_3d: Some(self.shape),
            colors: Some(BotColorsPatch { primary: color.clone(), accent: color, ..Default::default() }),
            starters: Some(self.starters),
            capabilities: Some(self.can),
            ..Default::default()
        };
        (bot, recipes)
    }
}

fn looks_personal(line: &str) -> bool {
    line.split_whitespace().any(|w| {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric() && c != '/' && c != '~' && c != '+');
        let mail = w.split_once('@').is_some_and(|(a, b)| !a.is_empty() && b.contains('.'));
        mail || w.starts_with("/home/") || w.starts_with("/Users/") || w.starts_with("~/")
    }) || {
        // A phone, card or account number: nine digits or more, with no more than one sign between them.
        let mut run = 0;
        let mut gap = 0;
        line.chars().any(|c| {
            if c.is_ascii_digit() {
                run += 1;
                gap = 0;
            } else if matches!(c, ' ' | '-' | '(' | ')') && gap < 1 {
                gap += 1;
            } else {
                run = 0;
            }
            run >= 9
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invoice() -> Shared {
        let mut bot = crate::bots::builtin_bots().remove(0);
        bot.name = "Invoice bot".into();
        bot.instructions = "Send bills to kim@example.com. Be polite.".into();
        bot.harness = "claude".into();
        bot.custom_mcps = vec!["my-bank".into()];
        let recipe = Recipe {
            name: "Send a bill".into(),
            steps: vec!["Open the sheet.".into()],
            inputs: vec![Input { name: "client".into(), example: "Kim Larsen".into() }],
            ..Default::default()
        };
        Shared::of(&bot, &[recipe])
    }

    #[test]
    fn a_bot_goes_through_a_link_without_what_is_yours() {
        let link = invoice().link().unwrap();
        let got = Shared::read(&format!("  {link}\n")).unwrap();
        assert_eq!((got.name.as_str(), got.shown[0].inputs[0].as_str()), ("Invoice bot", "client"));
        let raw = String::from_utf8(URL_SAFE_NO_PAD.decode(link.rsplit_once("#bot=").unwrap().1).unwrap()).unwrap();
        assert!(!raw.contains("Larsen") && !raw.contains("my-bank") && !raw.contains("claude"), "{raw}");
assert!(got.personal().iter().any(|l| l.contains("kim@example")), "{:?}", got.personal());
        let (bot, recipes) = got.into_bot();
        assert!(bot.harness.is_none() && bot.custom_mcps.is_none() && bot.desktop_mode.is_none());
        assert_eq!(recipes.len(), 1);
    }

    #[test]
    fn personal_lines_are_pointed_out() {
        for line in ["Write to kim@example.com", "Call +45 12 34 56 78 9", "Use /home/kim/tax", "Look in ~/Invoices"] {
            assert!(looks_personal(line), "{line}");
        }
        for line in ["Do it at 10:30 on 12 May 2026", "Be kind", "Use at most 3 of 12 @ a time"] {
            assert!(!looks_personal(line), "{line}");
        }
    }

    #[test]
    fn a_broken_or_strange_link_is_refused_in_words() {
        assert!(Shared::read("https://example.com").is_err());
        assert!(Shared::read(&invoice().link().unwrap()[..90]).is_err());
        let newer = URL_SAFE_NO_PAD.encode(br##"{"v":2,"name":"x"}"##);
        assert!(Shared::read(&newer).unwrap_err().to_string().contains("newer"));
        let odd = URL_SAFE_NO_PAD.encode(br##"{"v":1,"name":"x","color":"url(evil)","can":["root"]}"##);
        let odd = Shared::read(&odd).unwrap();
        assert_eq!(odd.color, "#2563EB");
        assert!(!odd.can.contains(&"root".to_string()));
    }
}
