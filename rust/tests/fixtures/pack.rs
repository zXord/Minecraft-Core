use anyhow::Result;
use minecraft_core::{
    install,
    job::Job,
    net::Web,
    packs::{
        plan::{Review, ServerOptions},
        remote,
    },
    profile::Server,
    runtime::Runtime,
    storage::{Root, write_json},
};
use serde_json::json;
use sha2::{Digest, Sha256, Sha512};
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
};
pub fn runtime() -> Result<Runtime> {
    Runtime::new("1.21.1", "vanilla", "1.21.1")
}
pub fn fixture(root: &Root) -> Result<()> {
    let rt = runtime()?;
    let server = Server {
        version: Some(rt.minecraft_version.clone()),
        network_access: "loopback".into(),
        ..Default::default()
    };
    let mut server = server;
    server.save(root)?;
    fs::write(root.child("server.jar")?, b"fixture")?;
    fs::write(
        root.child("server.properties")?,
        b"motd=keep\nserver-port=25565\nserver-ip=127.0.0.1\n",
    )?;
    fs::write(root.child("eula.txt")?, b"eula=true\n")?;
    root.dir("java/java-21/bin")?;
    fs::write(
        root.child("java/java-21/bin/java.exe")?,
        b"fixture, not executable",
    )?;
    fs::write(
        root.child("java/java-21/release")?,
        b"JAVA_VERSION=\"21.0.1\"\n",
    )?;
    record_server(root)
}

pub fn record_server(root: &Root) -> Result<()> {
    let rt = runtime()?;
    let jar = fs::read(root.child("server.jar")?)?;
    root.dir(".minecraft-core-state")?;
    write_json(
        &root.child(install::RECORD)?,
        &json!({"formatVersion":1,"runtime":rt,"loader":{"family":"vanilla"},"artifacts":[
            {"relativePath":"server.jar","size":jar.len(),"sha256":hex::encode(Sha256::digest(&jar)),"sha512":hex::encode(Sha512::digest(&jar))}
        ]}),
    )?;
    assert_eq!(install::verify_runtime(root, &Job::default())?, Some(rt));
    Ok(())
}
pub fn create(path: &Path, version: &str, files: &[(&str, &str)]) -> Result<()> {
    let mut zip = zip::ZipWriter::new(File::create(path)?);
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("modrinth.index.json", options)?;
    serde_json::to_writer(
        &mut zip,
        &json!({"formatVersion":1,"game":"minecraft","versionId":version,"name":"Example Pack",
        "dependencies":{"minecraft":"1.21.1"},"files":[]}),
    )?;
    for (name, body) in files {
        zip.start_file(format!("overrides/{name}"), options)?;
        zip.write_all(body.as_bytes())?;
    }
    zip.finish()?;
    Ok(())
}
pub fn review(root: &Root, path: &Path, web: &Web) -> Result<Review> {
    let job = Job::default();
    let pack = remote::local(path, &job)?;
    let options = ServerOptions {
        config: Server::load(root)?,
        runtime: runtime()?,
        accept: false,
        repair: false,
        choices: vec![],
    };
    Review::server(root, pack, options, web, &job)
}
