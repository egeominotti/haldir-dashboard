//! Texts Haldir writes for a person to keep: reports and snippets for a site.
//! None of these commands changes the node.

use serde::Deserialize;

use super::Source;
use crate::actions::plan::sentence;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextCommand {
    /// For how many hours back.
    Report {
        json: bool,
        hours: Hours,
    },
    Bait(Site),
    WordPressPlugin,
}

/// Up to the longest time Haldir may keep events; zero is everything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "u32")]
pub struct Hours(u32);

impl TryFrom<u32> for Hours {
    type Error = &'static str;

    fn try_from(hours: u32) -> Result<Self, Self::Error> {
        if hours <= 87_600 { Ok(Self(hours)) } else { Err("a report covers at most ten years") }
    }
}

/// What the site is made with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Site {
    Html,
    Nginx,
    Caddy,
    Wordpress,
    Laravel,
    Express,
    Nextjs,
    Fastapi,
    Django,
    Go,
    Spring,
    Aspnet,
    Rails,
}

impl Site {
    const fn argument(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Nginx => "nginx",
            Self::Caddy => "caddy",
            Self::Wordpress => "wordpress",
            Self::Laravel => "laravel",
            Self::Express => "express",
            Self::Nextjs => "nextjs",
            Self::Fastapi => "fastapi",
            Self::Django => "django",
            Self::Go => "go",
            Self::Spring => "spring",
            Self::Aspnet => "aspnet",
            Self::Rails => "rails",
        }
    }
}

impl TextCommand {
    fn arguments(self) -> String {
        match self {
            Self::Report { json, hours } => {
                let format = if json { "json" } else { "markdown" };
                format!("report --format {format} --since-hours {} --limit 50000", hours.0)
            }
            Self::Bait(site) => format!("emit-bait --format {}", site.argument()),
            Self::WordPressPlugin => "emit-wp-plugin".into(),
        }
    }
}

impl Source {
    pub async fn text(&self, command: TextCommand) -> Result<String, String> {
        let node = match self {
            Self::Demo(node) => return node.text(command),
            Self::Ssh(node) | Self::Local(node) => node,
        };
        let why = |why: String| sentence(format!("`{}` could not answer: {why}", node.id()));
        node.ready().map_err(sentence)?;
        let ran = node.haldir(&command.arguments()).await.map_err(|trouble| why(trouble.text()))?;
        if ran.ok() && !ran.text.trim().is_empty() { Ok(ran.text + "\n") } else { Err(why(ran.reason())) }
    }
}
