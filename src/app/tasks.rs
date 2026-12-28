//! What each tab uses, for the task manager and for the card of a tab.
use super::*;
use crate::usage::{self, HIGH_MEMORY, Part, Share};

/// What a page can be using, as bits.
pub(super) const CAMERA: u8 = 1;
pub(super) const MICROPHONE: u8 = 2;
pub(super) const SCREEN: u8 = 4;
/// The page has read the position of the computer.
pub(super) const POSITION: u8 = 8;

/// A line of the card: icon, text, and whether it deserves attention.
pub(super) struct Fact {
    pub icon: &'static str,
    pub text: String,
    pub strong: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum TabTask {
    Show,
    Sleep,
}

/// `43.1 MB`, written the way of the language.
pub(super) fn size_text(bytes: u64) -> String {
    let mega = bytes as f64 / 1048576.0;
    let (n, unit) = if mega >= 1000.0 { (mega / 1024.0, "unit_gb") } else { (mega, "unit_mb") };
    if mega < 1.0 {
        return t("unit_kb").replace("{0}", &(mega * 1024.0).ceil().to_string());
    }
    let n = if n >= 100.0 { format!("{n:.0}") } else { format!("{n:.1}") };
    t(unit).replace("{0}", &n.replace('.', &t("decimal_mark")))
}
/// `12 min`, written the way of the language.
pub(super) fn time_text(seconds: f64) -> String {
    let (n, unit) = match seconds {
        s if s < 59.5 => (s.round().max(1.0), "unit_second"),
        s if s < 3570.0 => ((s / 60.0).round(), "unit_minute"),
        s => ((s / 360.0).round() / 10.0, "unit_hour"),
    };
    t(unit).replace("{0}", &n.to_string().replace('.', &t("decimal_mark")))
}

impl App {
    /// What the card of a tab says under its title.
    pub(super) fn facts(&self, o: &Tab) -> Vec<Fact> {
        let media = o.media();
        let uses = [
            (media & CAMERA != 0, "\u{E722}", "uses_camera", true),
            (media & MICROPHONE != 0, "\u{E720}", "uses_microphone", true),
            (media & SCREEN != 0, "\u{E7F4}", "uses_screen", true),
            (media & POSITION != 0, "\u{E707}", "uses_position", false),
            (o.audio && !o.muted, "\u{E767}", "uses_sound", false),
            (o.audio && o.muted, "\u{E74F}", "uses_muted_sound", false),
            (o.notifies, "\u{EA8F}", "uses_notifications", false),
        ];
        let fact = |icon, text, strong| Fact { icon, text, strong };
        let mut v: Vec<_> = uses.into_iter().filter(|u| u.0).map(|u| fact(u.1, t(u.2), u.3)).collect();
        let Some(p) = &o.page else {
            v.push(fact("\u{E708}", t("memory_none"), false));
            return v;
        };
        // The line keeps its place while the measure is on its way.
        let memory = p.frame().and_then(|f| self.data.usage.page(f)).map(|s| s.memory);
        let (high, asleep) = (memory.is_some_and(|m| m >= HIGH_MEMORY), o.state == TabState::Asleep);
        let name = match (high, asleep) {
            (true, _) => "memory_high",
            (_, true) => "memory_asleep",
            _ => "memory_use",
        };
        let icon = if asleep { "\u{E708}" } else { "\u{E9D9}" };
        v.push(fact(icon, t(name).replace("{0}", &memory.map_or("\u{2026}".into(), size_text)), high));
        v
    }
    pub(super) fn measure(&self) {
        if let Some(env) = &self.data.env {
            let _ = usage::measure(env, |v| post(Event::Measured(v)));
        }
    }

    /// Tabs of this window for the task manager, with the number of their page in the engine.
    pub fn task_rows(&self) -> Vec<(u32, serde_json::Value)> {
        let row = |o: &Tab| {
            let frame = o.page.as_ref()?.frame()?;
            let s = self.data.usage.page(frame).unwrap_or_default();
            // The list can be open in another window, so it says nothing about private pages.
            let (title, detail) = match (self.private, o.is_site()) {
                (true, _) => (t("private_window"), ""),
                (_, true) => (o.name(), host(&o.url)),
                _ => (o.name(), ""),
            };
            let row = serde_json::json!({
                "id": o.id, "title": title, "detail": detail, "memory": s.memory, "processor": s.processor,
                "asleep": o.state == TabState::Asleep, "high": s.memory >= HIGH_MEMORY,
                "shown": self.visible.contains(&o.id),
            });
            Some((frame, row))
        };
        self.tabs.iter().filter_map(row).collect()
    }
    /// `tabs` come from every window.
    pub fn measured(&mut self, tabs: &[(u32, serde_json::Value)]) {
        self.refresh_preview();
        let pages: Vec<u64> = self.tabs.iter().filter(|o| o.url == TASKS_URL).map(|o| o.id).collect();
        if pages.is_empty() {
            return;
        }
        let known = tabs.iter().map(|t| t.0).collect();
        let (mut extensions, mut own) = (BTreeMap::<String, Share>::new(), Share::default());
        for (url, s) in self.data.usage.others(&known) {
            let id = url.strip_prefix("chrome-extension://").and_then(|u| u.split('/').next());
            match id.and_then(|id| self.data.extensions.iter().find(|x| x.id == id)) {
                Some(x) => extensions.entry(x.name.clone()).or_default().add(s),
                None => own.add(s),
            }
        }
        let line = |title: String, s: Share| serde_json::json!({ "title": title, "memory": s.memory, "processor": s.processor });
        own.add(self.data.usage.part(Part::Other));
        let part = |name, p| line(t(name), self.data.usage.part(p));
        let all = serde_json::json!({
            "tabs": tabs.iter().map(|t| &t.1).collect::<Vec<_>>(),
            "extensions": extensions.into_iter().map(|(n, s)| line(n, s)).collect::<Vec<_>>(),
            "parts": [
                part("task_window", Part::Lys), part("task_engine", Part::Browser),
                part("task_graphics", Part::Graphics), line(t("task_other"), own),
            ],
        });
        pages.into_iter().for_each(|id| self.send(id, "tasks", all.clone()));
    }
    pub(super) fn tasks_message(&mut self, key: &str, v: &serde_json::Value) {
        let id = v.as_u64().unwrap_or(0);
        match key {
            "measure" => self.measure(),
            "show" => post(Event::TabTask(id, TabTask::Show)),
            "sleep" => post(Event::TabTask(id, TabTask::Sleep)),
            "close" => post(Event::Action(Action::CloseTab(id))),
            _ => {}
        }
    }
    pub(super) fn tab_task(&mut self, id: u64, task: TabTask) {
        if task == TabTask::Show {
            self.select(id);
            window::bring_to_front(self.hwnd);
        } else if !self.visible.contains(&id) {
            if let Some(o) = self.tab_mut(id) {
                o.unload();
            }
            self.invalidate();
        }
    }
}
