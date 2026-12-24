//! Pairing only publishes a client descriptor in the launcher profile. It
//! shares the write gate with pack changes but never changes a running game.
use super::*;
use crate::packs::companion::{self, Descriptor};
use crate::transaction;

fn reviewed_pack(root: &Root, expected: &str) -> Result<state::Installed> {
    let pack = state::read(root, Kind::Server)?.context("The server pack was removed.")?;
    ensure!(
        pack.fingerprint()? == expected,
        "The server pack changed. Select the client archive again."
    );
    Ok(pack)
}

impl Hub {
    #[cfg(feature = "desktop")]
    pub(crate) fn reviewed_server_pack(
        &self,
        id: &str,
        expected: &str,
    ) -> Result<state::Installed> {
        let root = self.server(id)?;
        transaction::ensure_ready(&root)?;
        reviewed_pack(&root, expected)
    }

    pub fn pair_client_pack(&self, id: &str, descriptor: &Descriptor, job: &Job) -> Result<()> {
        job.check()?;
        let root = self.server(id)?;
        let _write = transaction::writer(&root)?;
        let pack = reviewed_pack(&root, &descriptor.server_fingerprint)?;
        descriptor.validate()?;
        let source = pack.source.as_ref().context("No server source")?;
        ensure!(
            descriptor.status == "ready"
                && descriptor.runtime.as_ref() == Some(&pack.runtime)
                && descriptor.server_version == source.version
                && descriptor
                    .source
                    .as_ref()
                    .is_some_and(|candidate| source.accepts(candidate)),
            "Choose a matching client from this release"
        );
        state::verify_mods(&root, &pack, job)
            .context("The server mods changed. Verify the modpack first.")?;
        ensure!(
            install::verify_runtime(&root, job)?.as_ref() == Some(&pack.runtime),
            "The server runtime changed. Verify the modpack first."
        );
        ensure!(
            root == self.server(id)?,
            "The server folder changed during pairing"
        );
        job.begin_commit()?;
        companion::remember(&self.profile, id, descriptor)
    }
}
