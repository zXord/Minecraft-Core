use super::*;

impl Desktop {
    pub(super) fn profile_prompt(&mut self, ui: &mut Ui, item: &Instance) -> Result<()> {
        if let Some(height) = self.signin_height(false) {
            let pane = self.player_stage(ui, item, height);
            self.browser_prompt(ui, pane, false);
            return Ok(());
        }
        let enabled = !self.busy();
        let retry = self.friend.retry_saved;
        let saved = retry || !self.friend.accounts.is_empty();
        let pane = self.player_stage(ui, item, 131.);
        let body = pane.shrink(22.);
        left(
            ui,
            body.min + vec2(0., 13.),
            "Sign in to play Java Edition",
            bold(21.),
            WHITE,
        );
        if item.is_standalone()
            && self.friend.config.personal_pack.is_some()
            && ActionStyle::Secondary.button(
                ui,
                at(body.right() - 142., body.top() - 6., 142., 36.),
                Some(Icon::Box),
                "Edit content",
                enabled,
                15.,
            )
        {
            self.go(Page::Mods);
            return Ok(());
        }
        let width = if saved {
            body.width() * 0.54
        } else {
            body.width()
        };
        let login = at(body.left(), body.top() + 42., width, 46.);
        if scene::cta(
            ui,
            login,
            Icon::KeyRound,
            "Sign in with Microsoft",
            enabled,
            17.,
        ) {
            self.sign_in();
        }
        if saved
            && pack_button(
                ui,
                at(
                    login.right() + 12.,
                    login.top(),
                    body.width() - width - 12.,
                    46.,
                ),
                if retry {
                    "Retry saved login"
                } else {
                    "Use saved account"
                },
                false,
                enabled,
            )
        {
            if retry {
                self.refresh_saved_login();
            } else {
                self.connection_settings();
            }
        }
        Ok(())
    }
}
