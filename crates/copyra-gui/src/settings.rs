//! Choices remembered between runs, as `key=value` lines.

use std::fs;
use std::path::PathBuf;

use copyra_core::default_dir;

#[derive(Clone, PartialEq)]
pub struct Settings {
    pub dark: bool,
    pub verify: bool,
}

fn file() -> Option<PathBuf> {
    Some(default_dir()?.parent()?.join("settings.txt"))
}

impl Settings {
    pub fn load() -> Self {
        let text = file().and_then(|f| fs::read_to_string(f).ok());
        let text = text.unwrap_or_default();
        let has = |line: &str| text.lines().any(|l| l == line);
        Self {
            dark: !has("theme=light"),
            verify: has("verify=true"),
        }
    }

    /// Losing a preference is not worth interrupting anyone for.
    pub fn save(&self) {
        let Some(file) = file() else { return };
        let theme = if self.dark { "dark" } else { "light" };
        let text = format!("theme={theme}\nverify={}\n", self.verify);
        if let Some(dir) = file.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(file, text);
    }
}
