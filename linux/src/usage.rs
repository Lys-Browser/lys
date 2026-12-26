//! What Lys and its pages use: memory, processor and battery.
use crate::engine::{RENDERER, on_chromium};
use cef::*;
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

/// Comes before the name of an extension, in place of the address of a page.
pub const EXTENSION: &str = "extension:";
/// First number of the extensions, after those of the processes and of the pages.
const EXTENSIONS: u32 = 1 << 30;

/// A tab above this is worth a warning.
pub const HIGH_MEMORY: u64 = 800 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Part {
    /// The window of Lys itself.
    Lys,
    Browser,
    Graphics,
    /// Pages, and the extensions that run like pages.
    Page,
    Other,
}
pub struct Process {
    part: Part,
    id: u32,
    memory: u64,
    /// Processor time since it started, in units of 100 ns.
    time: u64,
    /// What Chromium says about its processor time, when it is the one that measures.
    processor: Option<f32>,
    /// Number and address of the pages it draws, whole or in part.
    pages: Vec<(u32, String)>,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Share {
    pub memory: u64,
    /// Part of the whole processor, from 0 to 100.
    pub processor: f32,
}
impl Share {
    pub fn add(&mut self, o: Share) {
        self.memory += o.memory;
        self.processor += o.processor;
    }
}

#[derive(Default)]
pub struct Usage {
    at: Option<Instant>,
    times: HashMap<u32, u64>,
    /// By number of the main frame.
    pages: HashMap<u32, (Share, String)>,
    parts: HashMap<Part, Share>,
}
impl Usage {
    pub fn update(&mut self, v: Vec<Process>) {
        let seconds = self.at.replace(Instant::now()).map_or(0.0, |t| t.elapsed().as_secs_f32());
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f32;
        let before = std::mem::replace(&mut self.times, v.iter().map(|p| (p.id, p.time)).collect());
        self.pages.clear();
        self.parts.clear();
        for p in v {
            let spent = before.get(&p.id).map_or(0, |t| p.time.saturating_sub(*t)) as f32 / 1e7;
            let own = if seconds > 0.0 { (spent / seconds / cores * 100.0).min(100.0) } else { 0.0 };
            let processor = p.processor.unwrap_or(own);
            if p.pages.is_empty() {
                let part = if p.part == Part::Page { Part::Other } else { p.part };
                self.parts.entry(part).or_default().add(Share { memory: p.memory, processor });
                continue;
            }
            // Several tabs of one site often share a process.
            let n = p.pages.len();
            let each = Share { memory: p.memory / n as u64, processor: processor / n as f32 };
            for (id, url) in p.pages {
                self.pages.entry(id).or_insert_with(|| (Share::default(), url)).0.add(each);
            }
        }
    }
    pub fn page(&self, frame: u32) -> Option<Share> {
        self.pages.get(&frame).map(|p| p.0)
    }
    pub fn part(&self, part: Part) -> Share {
        self.parts.get(&part).copied().unwrap_or_default()
    }
    /// Pages that are not one of these, such as those of extensions.
    pub fn others(&self, known: &HashSet<u32>) -> Vec<(&str, Share)> {
        self.pages.iter().filter(|p| !known.contains(p.0)).map(|(_, (s, url))| (url.as_str(), *s)).collect()
    }
}

/// Measures every process of Lys. Each page has said which ones draw it.
pub fn measure(then: impl FnOnce(Vec<Process>) + Send + 'static) {
    on_chromium(move || {
        let pages = crate::engine::processes();
        // Extensions are measured one by one by Chromium: they can share a process.
        let mut v = task_manager_get().map(|m| extensions(&m)).unwrap_or_default();
        let me = std::process::id();
        for id in children(me) {
            let names = threads(id);
            let number = names.first().and_then(|n| u32::from_str_radix(n.strip_prefix(RENDERER)?, 16).ok());
            let part = match number {
                Some(_) => Part::Page,
                None if id == me => Part::Lys,
                None if names.iter().any(|n| n.starts_with("VizCompositor") || n == "GpuWatchdog") => Part::Graphics,
                // A page that is not of a tab: one of an extension, which is already in the list.
                None if names.iter().any(|n| n == "Compositor") && !v.is_empty() => continue,
                None if names.iter().any(|n| n == "Compositor") => Part::Other,
                // Network, sound and storage. What is left only starts the others.
                None if names.iter().any(|n| n.starts_with("Chrome_ChildIO")) => Part::Other,
                None => Part::Browser,
            };
            let (memory, time) = counters(id);
            let of = pages.iter().filter(|p| number.is_some_and(|n| p.1.contains(&n))).map(|p| (p.0, p.2.clone()));
            v.push(Process { part, id, memory, time, processor: None, pages: of.collect() });
        }
        then(v);
    });
}
/// Names of the threads of a process, the main one first.
fn threads(id: u32) -> Vec<String> {
    let mut v: Vec<u32> = std::fs::read_dir(format!("/proc/{id}/task"))
        .into_iter()
        .flatten()
        .filter_map(|f| f.ok()?.file_name().to_str()?.parse().ok())
        .collect();
    v.sort_by_key(|t| (*t != id, *t));
    let name = |t: &u32| std::fs::read_to_string(format!("/proc/{id}/task/{t}/comm")).unwrap_or_default();
    v.iter().map(|t| name(t).trim_end().to_string()).collect()
}
/// This process and all those under it.
fn children(me: u32) -> Vec<u32> {
    let all = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    let all: Vec<(u32, u32)> = all
        .filter_map(|f| {
            let id = f.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(f.path().join("stat")).ok()?;
            Some((id, stat.rsplit_once(") ")?.1.split(' ').nth(1)?.parse().ok()?))
        })
        .collect();
    let mut v = vec![me];
    let mut i = 0;
    while i < v.len() {
        v.extend(all.iter().filter(|p| p.1 == v[i]).map(|p| p.0).collect::<Vec<_>>());
        i += 1;
    }
    v
}
fn extensions(m: &TaskManager) -> Vec<Process> {
    let mut ids = vec![0; m.tasks_count()];
    m.task_ids_list(Some(&mut ids));
    let read = |id: i64| {
        let mut x = TaskInfo::default();
        let found = m.task_info(id, Some(&mut x)) != 0 && x.type_ == TaskType::EXTENSION;
        // Chromium writes "Extension: Name", in its own language.
        let title = x.title.to_string();
        let name = title.split_once(": ").map_or(title.as_str(), |t| t.1).to_string();
        let id = EXTENSIONS + id as u32;
        let cores = x.number_of_processors.max(1) as f64;
        found.then(|| Process {
            part: Part::Page,
            id,
            memory: x.memory.max(0) as u64,
            time: 0,
            processor: Some((x.cpu_usage.max(0.0) / cores) as f32),
            pages: vec![(id, format!("{EXTENSION}{name}"))],
        })
    };
    ids.into_iter().filter_map(read).collect()
}
/// Memory that no other process shares, and processor time in units of 100 ns.
fn counters(id: u32) -> (u64, u64) {
    let read = |name: &str| std::fs::read_to_string(format!("/proc/{id}/{name}")).unwrap_or_default();
    let line = |text: &str, name: &str| -> u64 {
        let l = text.lines().find_map(|l| l.strip_prefix(name)).and_then(|l| l.split_whitespace().next()?.parse().ok());
        l.unwrap_or(0) * 1024
    };
    let own = read("smaps_rollup");
    let memory = match line(&own, "Private_Dirty:") + line(&own, "Private_Clean:") {
        // The processes that Chromium locks up only show this.
        0 => line(&read("status"), "RssAnon:"),
        n => n,
    };
    // The name of the program can hold spaces, and ends with the last parenthesis.
    let stat = read("stat");
    let fields: Vec<u64> = stat
        .rsplit_once(") ")
        .map(|s| s.1.split(' ').skip(11).take(2).filter_map(|n| n.parse().ok()).collect())
        .unwrap_or_default();
    // The kernel always counts in hundredths of a second here.
    (memory, fields.iter().sum::<u64>() * 100_000)
}

/// Part of the memory of the computer in use, from 0 to 100.
pub fn memory_load() -> u32 {
    let text = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let find =
        |name: &str| text.lines().find_map(|l| l.strip_prefix(name)?.split_whitespace().next()?.parse::<u64>().ok());
    let (Some(all), Some(free)) = (find("MemTotal:"), find("MemAvailable:")) else { return 0 };
    (100 - (free * 100 / all.max(1)).min(100)) as u32
}
/// Charge of the battery while the computer runs on it.
pub fn battery() -> Option<u8> {
    let read = |d: &std::path::Path, name: &str| Some(std::fs::read_to_string(d.join(name)).ok()?.trim().to_string());
    let all: Vec<_> = std::fs::read_dir("/sys/class/power_supply").ok()?.flatten().map(|d| d.path()).collect();
    // Mice and headsets have batteries too.
    let is_own = |d: &std::path::Path| read(d, "scope").is_none_or(|s| s != "Device");
    let d = all.iter().find(|d| read(d, "type").as_deref() == Some("Battery") && is_own(d))?;
    if read(d, "status")? != "Discharging" {
        return None;
    }
    read(d, "capacity")?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shares_a_process_between_its_pages() {
        let process = |id, memory, pages: &[u32]| Process {
            part: Part::Page,
            id,
            memory,
            time: 0,
            processor: None,
            pages: pages.iter().map(|p| (*p, String::new())).collect(),
        };
        let mut u = Usage::default();
        u.update(vec![process(1, 100, &[7, 8]), process(2, 30, &[7]), process(3, 5, &[])]);
        assert_eq!((u.page(7).unwrap().memory, u.page(8).unwrap().memory), (80, 50));
        assert_eq!(u.part(Part::Other).memory, 5);
        assert_eq!(u.others(&HashSet::from([7])).len(), 1);
        assert!(counters(std::process::id()).0 > 100_000 && memory_load() > 0);
    }
}
