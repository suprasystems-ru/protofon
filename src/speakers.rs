//! Имена слотов спикеров: глобальный реестр и сайдкар архива.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const DEFAULT_SLOTS: usize = 4;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpeakerSlot {
    pub id: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct SpeakerBook {
    #[serde(default)]
    pub slots: Vec<SpeakerSlot>,
}

impl SpeakerBook {
    pub fn with_default_slots() -> Self {
        let mut b = Self::default();
        for i in 1..=DEFAULT_SLOTS { b.ensure_slot(&slot_id(i)); }
        b
    }

    pub fn global_path(root: &Path) -> PathBuf { root.join("speakers.json") }

    pub fn archive_path(archive: &Path) -> PathBuf {
        let name = archive.file_name().and_then(|s| s.to_str()).unwrap_or("archive.txt");
        archive.with_file_name(format!("{name}.speakers.json"))
    }

    pub fn load_global(root: &Path) -> Self {
        let p = Self::global_path(root);
        let mut b = std::fs::read_to_string(&p).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(Self::with_default_slots);
        b.trim_blank_extra();
        b
    }

    pub fn save_global(&self, root: &Path) -> Result<(), String> {
        let p = Self::global_path(root);
        let s = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&p, s).map_err(|e| format!("Не удалось сохранить {}: {e}", p.display()))
    }

    pub fn load_archive(archive: &Path) -> Option<Self> {
        let p = Self::archive_path(archive);
        let mut b: Self = std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str(&s).ok())?;
        b.trim_blank_extra();
        Some(b)
    }

    pub fn save_archive(&self, archive: &Path) -> Result<(), String> {
        let p = Self::archive_path(archive);
        let s = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&p, s).map_err(|e| format!("Не удалось сохранить {}: {e}", p.display()))
    }

    pub fn ensure_slot(&mut self, id: &str) -> &mut SpeakerSlot {
        if let Some(idx) = self.slots.iter().position(|s| s.id == id) {
            return &mut self.slots[idx];
        }
        self.slots.push(SpeakerSlot { id: id.to_string(), name: String::new() });
        let n = self.slots.len() - 1;
        &mut self.slots[n]
    }

    fn trim_blank_extra(&mut self) {
        if self.slots.len() > DEFAULT_SLOTS && self.slots[DEFAULT_SLOTS..].iter().all(|s| s.name.trim().is_empty()) {
            self.slots.truncate(DEFAULT_SLOTS);
        }
    }

    pub fn add_slot(&mut self) -> String {
        let mut n = self.slots.len() + 1;
        loop {
            let id = slot_id(n);
            if !self.slots.iter().any(|s| s.id == id) {
                self.ensure_slot(&id);
                return id;
            }
            n += 1;
        }
    }

    pub fn rename(&mut self, id: &str, name: &str) -> bool {
        let slot = self.ensure_slot(id);
        slot.name = name.trim().to_string();
        true
    }

    pub fn get_name(&self, id: &str) -> String {
        self.slots.iter().find(|s| s.id == id).map(|s| s.name.clone()).unwrap_or_default()
    }

    pub fn display(&self, id: &str) -> String {
        let name = self.get_name(id);
        if name.trim().is_empty() { default_display(id) } else { name.trim().to_string() }
    }

    pub fn apply_to_segments(&self, segments: &mut [crate::engine::Segment]) {
        for s in segments.iter_mut() {
            if s.speaker_id.trim().is_empty() { s.speaker_id = "SPEAKER_01".into(); }
            s.speaker = self.display(&s.speaker_id);
        }
    }
}

pub fn slot_id(n: usize) -> String { format!("SPEAKER_{n:02}") }

pub fn default_display(id: &str) -> String {
    let n = id.strip_prefix("SPEAKER_").and_then(|x| x.parse::<usize>().ok()).unwrap_or(1);
    format!("Спикер {n}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_slots_and_display() {
        let b = SpeakerBook::with_default_slots();
        assert_eq!(b.slots.len(), DEFAULT_SLOTS);
        assert_eq!(b.display("SPEAKER_01"), "Спикер 1");
        assert_eq!(b.display("SPEAKER_04"), "Спикер 4");
    }

    #[test]
    fn rename_and_reset() {
        let mut b = SpeakerBook::with_default_slots();
        b.rename("SPEAKER_02", "Мария");
        assert_eq!(b.display("SPEAKER_02"), "Мария");
        b.rename("SPEAKER_02", "  ");
        assert_eq!(b.display("SPEAKER_02"), "Спикер 2");
    }

    #[test]
    fn global_and_archive_round_trip() {
        let root = std::path::PathBuf::from("tmp").join(format!("test-speakers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut b = SpeakerBook::with_default_slots();
        b.rename("SPEAKER_01", "Иван");
        b.save_global(&root).unwrap();
        let loaded = SpeakerBook::load_global(&root);
        assert_eq!(loaded.display("SPEAKER_01"), "Иван");
        let archive = root.join("meeting.txt");
        b.save_archive(&archive).unwrap();
        assert_eq!(SpeakerBook::load_archive(&archive).unwrap().display("SPEAKER_01"), "Иван");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn add_slot_is_unique() {
        let mut b = SpeakerBook::with_default_slots();
        let id = b.add_slot();
        assert_eq!(id, slot_id(DEFAULT_SLOTS + 1));
        b.rename(&id, "Новый");
        assert_eq!(b.display(&id), "Новый");
    }
}
