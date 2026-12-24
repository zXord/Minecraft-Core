use super::*;

struct Explanation {
    code: &'static str,
    title: &'static str,
    summary: &'static str,
}
fn explain(reason: &str) -> Explanation {
    let text = reason.to_lowercase();
    let has = |values: &[&str]| values.iter().any(|s| text.contains(s));
    let (code, title, summary) = if has(&["checksum", "verification", "digest", "hash mismatch"]) {
        (
            "checksum",
            "File didn’t match",
            "Try again or ask the host to check this file.",
        )
    } else if has(&["timeout", "timed out"]) {
        (
            "timeout",
            "Download timed out",
            "The source took too long to respond. Try again in a few minutes.",
        )
    } else if has(&[
        "connection",
        "connect to",
        "network",
        "could not contact",
        "dns",
        "sending request",
        "error decoding response",
    ]) {
        (
            "network",
            "Connection interrupted",
            "Check your connection and try again.",
        )
    } else if has(&["http 5", "host could not send"]) {
        (
            "server",
            "Server unavailable",
            "The server couldn’t send the file. Try again or check with the host.",
        )
    } else {
        (
            "other",
            "Download failed",
            "Check the file and its source before you retry.",
        )
    };
    Explanation {
        code,
        title,
        summary,
    }
}
pub(super) fn category(raw: &str) -> &'static str {
    explain(raw).title
}
fn attempts(file: &Entry) -> u8 {
    if matches!(file.origin, Origin::Provider(_)) {
        3
    } else {
        1
    }
}
pub(super) fn report(file: &Entry, reason: &str) -> String {
    let kind = explain(reason);
    crate::diagnostics::scrub(&format!(
        "{}\nFile: {}\nSource: {}\nAttempt: {} of {}\nError Type: {}\n{}",
        kind.title,
        file.name,
        source(file.origin),
        file.attempt,
        attempts(file),
        kind.code,
        reason
    ))
}

pub(super) fn modal(
    ctx: &Context,
    file: &Entry,
    reason: &str,
    retry: bool,
    log: bool,
) -> Option<Action> {
    let info = explain(reason);
    let size = vec2(570., (ctx.content_rect().height() - 100.).clamp(290., 394.));
    let (close, event) = overlay(ctx, "mod-transfer-error", size, 171, |ui, r| {
        surface(ui, r, 16, PANEL, Stroke::new(1_f32, BORDER));
        let p = r.min + vec2(25., 39.);
        glyph(ui, p + vec2(13., 0.), Icon::TriangleAlert, 26., ERROR);
        left(ui, p + vec2(40., 0.), info.title, bold(23.), WHITE);
        if close_button(ui, at(r.right() - 59., r.top() + 18., 38., 38.), true) {
            return Some(Action::Back);
        }
        let body = at(
            r.left() + 25.,
            r.top() + 80.,
            r.width() - 50.,
            r.height() - 170.,
        );
        scroll_box(ui, body, "download-error-body", |ui| {
            let h = lines_height(ui, ui.available_width(), info.summary, regular(17.), 24.);
            let summary = row(ui, h);
            paragraph(ui, summary, info.summary, regular(17.), DIM, 24., false);
            row(ui, 16.);
            for (key, value) in [
                ("File", file.name.to_string()),
                ("Source", source(file.origin).into()),
                ("Attempt", format!("{} of {}", file.attempt, attempts(file))),
            ] {
                let item = row(ui, 31.);
                left(ui, item.left_center(), key, regular(15.), MUTED);
                let mut text = item;
                text.min.x += 104.;
                truncate(ui, text, &value, medium(15.), WHITE, Align::Max);
                ui.interact(text, ui.id().with(key), egui::Sense::hover())
                    .on_hover_text(value);
            }
            row(ui, 12.);
            let reason = crate::diagnostics::scrub(reason);
            let h = lines_height(ui, ui.available_width(), &reason, regular(14.), 20.);
            let r = row(ui, h);
            paragraph(ui, r, &reason, regular(14.), MUTED, 20., false);
        });
        let mut x = r.right() - 25.;
        for (label, w, primary, on, action) in [
            ("Try again", 141., true, retry, Action::Retry),
            ("Open log", 126., false, log, Action::Log),
            ("Copy details", 139., false, true, Action::Copy),
        ] {
            let b = at(x - w, r.bottom() - 65., w, 43.);
            if pack_button(ui, b, label, primary, on) {
                return Some(action);
            }
            x -= w + 12.;
        }
        None
    });
    event.or_else(|| close.then_some(Action::Back))
}
