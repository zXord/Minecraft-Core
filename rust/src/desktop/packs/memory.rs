//! Suggest a heap for a new player installation. The game uses additional
//! native memory. Leave room for Windows and a host on the same machine.
use super::*;

pub(super) struct Choice {
    pub(super) value: f64,
    suggested: u32,
    original: f64,
    initial: f64,
    stamp: Option<String>,
}

impl Choice {
    pub(super) fn for_pack(count: usize, root: &Root) -> Result<Option<Self>> {
        if count <= 20 {
            return Ok(None);
        }
        // A saved 2 GB can be a deliberate choice. Only prefill a higher
        // value when the profile has never stored a heap limit.
        let path = root.child(crate::profile::CLIENT_CONFIG)?;
        let settings = crate::storage::Settings::open(&path)?;
        let prefs = control::Client::from_settings(&settings)?;
        let fresh = prefs.max_memory == control::Client::default().max_memory
            && settings.read::<Value>()?.get("maxMemory").is_none();
        Ok(Self::suggest(count, &prefs, fresh))
    }

    pub(super) fn for_new_profile(count: usize) -> Option<Self> {
        (count > 20)
            .then(|| Self::suggest(count, &control::Client::default(), true))
            .flatten()
    }

    fn suggest(count: usize, prefs: &control::Client, fresh: bool) -> Option<Self> {
        let mut pc = sysinfo::System::new();
        pc.refresh_memory();
        Self::bounded(
            count,
            prefs,
            fresh,
            pc.total_memory(),
            pc.available_memory(),
        )
    }

    pub(super) fn bounded(
        count: usize,
        prefs: &control::Client,
        fresh: bool,
        total: u64,
        available: u64,
    ) -> Option<Self> {
        let target = match count {
            0..=20 => return None,
            21..=50 => 4,
            51..=149 => 6,
            _ => 8,
        };
        let gib = 1u64 << 30;
        let half = (total.saturating_add(gib / 2) / gib) / 2;
        let headroom = (available / gib).saturating_sub(2);
        let suggested = target.min(half).min(headroom) as u32;
        let original = prefs.max_memory;
        let value = if fresh && original == control::Client::default().max_memory {
            original.max(suggested as f64)
        } else {
            original
        };
        Some(Self {
            value,
            suggested,
            original,
            initial: value,
            stamp: prefs.stamp.clone(),
        })
    }

    // A user edit wins over a new suggestion when optional choices change.
    pub(super) fn carry_edit(&mut self, before: &Self) {
        if self.stamp == before.stamp && before.value != before.initial {
            self.value = before.value;
        }
    }

    pub(super) fn change(&self) -> Option<(f64, Option<String>)> {
        (self.value != self.original).then(|| (self.value, self.stamp.clone()))
    }

    pub(super) fn draw(&mut self, ui: &mut Ui, r: egui::Rect, enabled: bool) {
        let p = r.left_center();
        ui.painter().vline(
            r.left(),
            r.y_range().shrink(12.),
            egui::Stroke::new(1_f32, BORDER),
        );
        left(ui, p + vec2(14., -12.), "Max RAM (GB)", medium(16.), WHITE);
        Entry {
            fill: PANEL,
            border: BORDER,
            px: 16.,
            radius: 8,
            centered: true,
            enabled,
            ..Default::default()
        }
        .client_memory(
            ui,
            at(r.right() - 92., p.y - 20., 78., 40.),
            &mut self.value,
        );
        let hint = at(p.x + 14., p.y + 1., r.width() - 111., 24.);
        if self.suggested <= 2 {
            left(ui, hint.left_center(), "Low free RAM", regular(14.), WARN);
        } else if self.value < self.suggested as f64 {
            let label = format!("Use {} GB", self.suggested);
            let b = hit(ui, hint, &label, enabled);
            left(
                ui,
                hint.left_center(),
                &label,
                medium(15.),
                if b.hovered() { WHITE } else { LIGHT },
            );
            if b.clicked() {
                self.value = self.suggested as f64;
            }
        } else {
            left(
                ui,
                hint.left_center(),
                format!("Suggested {} GB", self.suggested),
                regular(14.),
                DIM,
            );
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installed_review_keeps_a_saved_limit_even_if_it_equals_the_default() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = Root::open(dir.path())?;
        let path = root.child(crate::profile::CLIENT_CONFIG)?;
        std::fs::write(
            &path,
            b"\xef\xbb\xbf{\"maxMemory\":2,\"offlineUsername\":\"Guest\"}",
        )?;
        let mut choice = Choice::for_pack(274, &root)?.unwrap();
        assert!(choice.change().is_none());
        assert_eq!(choice.value, 2.);
        choice.value = 4.;
        assert_eq!(
            choice.change(),
            Some((4., crate::storage::fingerprint(&path)?))
        );
        Ok(())
    }

    #[test]
    fn choosing_a_limit_retains_it_across_optional_file_changes_unless_settings_changed() {
        let mut prefs = control::Client::default();
        let mut original = Choice::bounded(274, &prefs, true, 32 << 30, 16 << 30).unwrap();
        original.value = 5.5;
        let mut next = Choice::bounded(100, &prefs, true, 32 << 30, 16 << 30).unwrap();
        next.carry_edit(&original);
        assert_eq!(next.value, 5.5);
        prefs.stamp = Some("edited".into());
        let mut other = Choice::bounded(100, &prefs, true, 32 << 30, 16 << 30).unwrap();
        other.carry_edit(&original);
        assert_eq!(other.value, 6.);
    }
    #[test]
    fn automatic_heap_is_limited_to_fresh_profiles_and_leaves_room_for_other_programs() {
        let mut prefs = control::Client::default();
        let choose = |n: usize, p: &control::Client, fresh, ram: u64, free: u64| {
            Choice::bounded(n, p, fresh, ram << 30, free << 30)
        };
        assert!(choose(20, &prefs, true, 64, 37).is_none());
        assert_eq!(choose(28, &prefs, true, 16, 10).unwrap().value, 4.);
        assert_eq!(choose(100, &prefs, true, 16, 10).unwrap().value, 6.);
        assert_eq!(choose(274, &prefs, true, 64, 28).unwrap().value, 8.);
        assert_eq!(choose(400, &prefs, true, 8, 7).unwrap().value, 4.);
        assert_eq!(choose(400, &prefs, true, 64, 5).unwrap().value, 3.);
        assert!(choose(400, &prefs, true, 0, 0).unwrap().change().is_none());
        assert!(
            choose(400, &prefs, false, 64, 32)
                .unwrap()
                .change()
                .is_none()
        );
        prefs.max_memory = 3.5;
        assert!(
            choose(400, &prefs, true, 64, 32)
                .unwrap()
                .change()
                .is_none()
        );
        prefs.max_memory = 12.;
        assert!(
            choose(400, &prefs, false, 64, 32)
                .unwrap()
                .change()
                .is_none()
        );
    }
}
