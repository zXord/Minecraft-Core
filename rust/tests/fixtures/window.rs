fn labels(shape: &Shape, out: &mut Vec<(String, Rect)>) {
    match shape {
        Shape::Text(s) => out.push((s.galley.text().to_string(), s.visual_bounding_rect())),
        Shape::Vec(shapes) => {
            for item in shapes {
                labels(item, out);
            }
        }
        _ => {}
    }
}
struct Window {
    app: Desktop,
    ctx: Context,
    time: f64,
    output: Vec<(String, Rect)>,
    clipboard: Option<String>,
    copied_image: Option<egui::ColorImage>,
    opened_urls: Vec<String>,
    size: egui::Vec2,
}
impl Window {
    fn open(root: &Root) -> Result<Self> {
        let ctx = Context::default();
        let app = Desktop::open(root.path(), &ctx)?;
        let mut w = Self {
            app,
            ctx,
            time: 0.,
            output: vec![],
            clipboard: None,
            copied_image: None,
            opened_urls: vec![],
            size: egui::vec2(1200., 800.),
        };
        w.settle();
        Ok(w)
    }
    fn tick(&mut self, events: Vec<Event>) {
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let frame = self.ctx.run(input, |ctx| self.app.draw(ctx));
        for cmd in frame.platform_output.commands {
            match cmd {
                egui::OutputCommand::CopyText(value) => self.clipboard = Some(value),
                egui::OutputCommand::CopyImage(value) => self.copied_image = Some(value),
                egui::OutputCommand::OpenUrl(url) => self.opened_urls.push(url.url),
            }
        }
        self.output.clear();
        for s in &frame.shapes {
            labels(&s.shape, &mut self.output);
        }
    }
    fn settle(&mut self) {
        let start = std::time::Instant::now();
        for _ in 0..4 {
            self.tick(vec![]);
        }
        // History is intentionally independent of the foreground task. The
        // schedule stays editable while Saved backups and Cleanup wait for
        // the worker. Wait only when the active view is still reading.
        // Concurrent backup and mod tests can keep the disk busy. Wait for
        // two idle frames in a row so a follow-up refresh also gets a turn.
        // Long, opt-in downloads have their own progress and timeout checks.
        let mut idle = 0;
        while start.elapsed() < std::time::Duration::from_secs(30) {
            self.tick(vec![]);
            if self.app.busy()
                || self.output.iter().any(|(text, _)| text == "Reading backups…")
            {
                idle = 0;
                std::thread::sleep(std::time::Duration::from_millis(12));
            } else {
                idle += 1;
                if idle == 2 {
                    break;
                }
            }
        }
    }
    fn dock(&mut self,label:&str){
        self.settle();
        let button=self.ctx.read_response(egui::Id::new(("dock",label)))
            .unwrap_or_else(||panic!("Missing dock action {label}"));
        assert!(Rect::from_min_size(Pos2::ZERO,self.size).contains_rect(button.rect));
        self.click_at(button.rect.center());
    }
    fn locate(&self, text: &str) -> Rect {
        if let Some(button)=self.ctx.read_response(egui::Id::new(("primary",text))).or_else(||self.ctx.read_response(egui::Id::new(("app-action",text)))){
            return button.rect;
        }
        if let Some(id)=match text{
            "Instances menu"=>Some("sidebar-toggle"),
            "Profile settings"=>Some("instance-settings"),
            _=>None
        }{
            return self.ctx.read_response(egui::Id::new(id)).expect("header action").rect;
        }
        if text == "Log settings" {
            return self
                .ctx
                .read_response(egui::Id::new(("log-tool", text)))
                .expect("log action")
                .rect;
        }
        if matches!(text, "Mod tools" | "Check compatibility")
            && let Some(resp) = self.ctx.read_response(egui::Id::new(("mod-action", text)))
        {
            return resp.rect;
        }
        if text == "⚙" {
            return self
                .ctx
                .read_response(egui::Id::new("app-settings-button"))
                .expect("Settings button")
                .rect;
        }
        if matches!(text, "Notifications" | "Notifications (1)") {
            return self
                .ctx
                .read_response(egui::Id::new("app-notifications"))
                .expect("Notifications button")
                .rect;
        }
        if text == "Server"
            && let Some((_, rect)) = self.output.iter().rev().find(|(s, _)| s == text)
        {
            return *rect;
        }
        if let Some((_, rect)) = self.output.iter().find(|(s, _)| s == text) {
            return *rect;
        }
        self.output
            .iter()
            .find(|(s, _)| s == text || s.ends_with(&format!(" {text}")))
            .unwrap_or_else(|| {
                panic!(
                    "No {text} in {:?}",
                    self.output
                        .iter()
                        .map(|(s, _)| if s.contains("secret=") {
                            "[private]"
                        } else {
                            s.as_str()
                        })
                        .collect::<Vec<_>>()
                )
            })
            .1
    }
    fn expect(&self, text: &str) {
        let rect = self.locate(text);
        assert!(
            rect.left() >= -1.0 && rect.right() <= self.size.x + 1.,
            "{text} {rect:?}"
        );
    }
    fn click(&mut self, text: &str) {
        let rect = self.locate(text);
        // The title bar and floating dock are fixed above the scrollable workspace.
        let header=matches!(text,"Instances menu"|"Profile settings"|"⚙"|"✖"|"✕"|"×");
        let top=(self.size.y/1041.).clamp(0.65,1.32)*93.+12.;
        let bottom=self.ctx.read_response(egui::Id::new(("dock","Content"))).map_or(self.size.y-17.,|b|b.rect.top()-21.);
        if !header && (rect.center().y<top||rect.center().y>bottom) {
            self.scroll((self.size.y * 0.5) - rect.center().y);
        }
        let target = self.locate(text).center();
        assert!(
            Rect::from_min_size(Pos2::ZERO, self.size).contains(target),
            "Control outside viewport {text} {target:?}"
        );
        self.click_at(target);
    }
    fn press(&mut self, key: egui::Key) {
        for pressed in [true, false] {
            self.tick(vec![Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
        }
        self.settle();
    }
    fn scroll(&mut self, points: f32) {
        // Keep the wheel inside the panel and clear of nested lists.
        let edge = (self.size.x * 0.022).clamp(11., 44.) + 3.;
        self.scroll_at(Pos2::new(edge, self.size.y * 0.55), points);
    }
    fn scroll_at(&mut self, pos: Pos2, points: f32) {
        self.tick(vec![Event::PointerMoved(pos)]);
        self.tick(vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., points),
            modifiers: Modifiers::NONE,
        }]);
        for _ in 0..12 {
            self.tick(vec![]);
        }
    }
    fn click_at(&mut self, pos: Pos2) {
        self.click_without_waiting(pos);
        self.settle();
    }
    fn click_without_waiting(&mut self, pos: Pos2) {
        self.tick(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.tick(vec![Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            }]);
        }
    }
}

impl Window {
    fn drop_file(&mut self, path: std::path::PathBuf) {
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            dropped_files: vec![egui::DroppedFile {
                path: Some(path),
                ..Default::default()
            }],
            ..Default::default()
        };
        let _ = self.ctx.run(input, |ctx| self.app.draw(ctx));
        self.settle();
    }
}
