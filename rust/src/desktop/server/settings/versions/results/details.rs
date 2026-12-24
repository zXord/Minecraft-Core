use super::*;
use std::sync::mpsc::{self, Receiver, TryRecvError};

type Answer = Result<(String, Vec<String>)>;
pub(super) struct Details {
    text: String,
    tags: Vec<String>,
    pending: Option<(Job, Receiver<Answer>)>,
    error: bool,
}
impl Drop for Details {
    fn drop(&mut self) {
        if let Some((job, _)) = self.pending.take() {
            job.cancel();
        }
    }
}
fn compact(count: u64) -> String {
    let (divisor, suffix) = if count >= 1_000_000 {
        (1e6, "M")
    } else if count >= 1000 {
        (1e3, "K")
    } else {
        return count.to_string();
    };
    let number = format!("{:.1}", count as f64 / divisor);
    format!("{}{suffix}", number.trim_end_matches(".0"))
}
fn load(web: &crate::net::Web, id: &str, name: &str) -> Answer {
    let data = web.json(&format!(
        "https://api.modrinth.com/v2/project/{}",
        crate::net::segment(id)?
    ))?;
    ensure!(
        data["id"] == id && data["project_type"] == "mod",
        "Unexpected Modrinth project"
    );
    let text = data["description"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("No description available.")
        .chars()
        .take(2000)
        .collect();
    let mut tags: Vec<String> = ["downloads", "followers"]
        .into_iter()
        .filter_map(|field| {
            data[field]
                .as_u64()
                .map(|n| format!("{} {field}", compact(n)))
        })
        .collect();
    if let Some(title) = data["title"]
        .as_str()
        .filter(|v| !v.is_empty() && *v != name)
    {
        tags.insert(0, title.chars().take(120).collect());
    }
    for (key, side) in [("client_side", "Client"), ("server_side", "Server")] {
        if let Some(value) = data[key].as_str().filter(|v| !v.is_empty()) {
            tags.push(format!("{side}: {}", value.replace('_', " ")));
        }
    }
    Ok((text, tags))
}
impl Details {
    pub(super) fn new(item: &Change, hub: &Hub, repaint: &Repaint) -> Self {
        let mut tags = vec![];
        let mut pending = None;
        let mut text = "This mod was added manually. Check the original download page for compatibility details.";
        if let Some(project) = item.project.clone() {
            tags.push("Source: Modrinth".to_owned());
            tags.push(item.file.clone());
            tags.push(format!("Project: {project}"));
            text = "Loading Modrinth details...";
            let job = Job::default();
            let web = hub.web.for_job(&job);
            let ctx = repaint.clone();
            let (tx, rx) = mpsc::channel();
            pending = Some((job, rx));
            let name = item.name.clone();
            std::thread::spawn(move || {
                let _ = tx.send(load(&web, &project, &name));
                ctx.request_repaint();
            });
        } else {
            tags.push(item.file.clone());
        }
        if item.location == mods::Location::Shared {
            tags.push(item.location.title().into());
        }
        Self {
            text: text.into(),
            tags,
            pending,
            error: false,
        }
    }
    pub(super) fn poll(&mut self) {
        let Some((_, rx)) = &self.pending else { return };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(Ok((text, tags))) => {
                self.text = text;
                self.tags.extend(tags);
            }
            _ => {
                self.error = true;
                self.text =
                    "Could not load Modrinth details. Close and reopen the details to retry."
                        .into();
            }
        }
        self.pending = None;
    }
    fn layout(&self, ui: &Ui, w: f32) -> (f32, Vec<Rect>, f32) {
        let text = lines_height(ui, w - 24.4, &self.text, regular(12.), 16.8);
        let mut x = 12.2;
        let mut y = 10.6 + text + 7.2;
        let mut boxes = vec![];
        for label in &self.tags {
            let size = (width(ui, label, regular(11.2)) + 12.).min(w - 24.4);
            if x > 12.2 && x + size > w - 12.2 {
                x = 12.2;
                y += 28.7;
            }
            boxes.push(at(x, y, size, 23.1));
            x += size + 5.6;
        }
        (text, boxes, y + 33.7)
    }
    pub(super) fn height(&self, ui: &Ui, w: f32) -> f32 {
        self.layout(ui, w).2 + 7.2
    }
    pub(super) fn paint(&self, ui: &Ui, r: Rect) {
        let (h, boxes, _) = self.layout(ui, r.width());
        surface(ui, r, 4, rgb(0x242f3c), Stroke::new(1_f32, LINE));
        paragraph(
            ui,
            at(r.left() + 12.2, r.top() + 10.6, r.width() - 24.4, h),
            &self.text,
            regular(12.),
            if self.error { STOP } else { TEXT },
            16.8,
            false,
        );
        for (b, label) in boxes.iter().zip(&self.tags) {
            let rect = b.translate(r.min.to_vec2());
            surface(ui, rect, 3, LINE, Stroke::new(1_f32, rgb(0x294d68)));
            truncate(
                ui,
                rect.shrink2(vec2(5., 0.)),
                label,
                regular(11.2),
                LIGHT,
                Align::Center,
            );
        }
    }
    #[cfg(test)]
    pub(super) fn fixture() -> Self {
        Self {
            text: "A sample project with a newer version for this server.".into(),
            tags: [
                "Source: Modrinth",
                "two.jar",
                "Project: TwoTwo12",
                "100K downloads",
                "800 followers",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            pending: None,
            error: false,
        }
    }
}
