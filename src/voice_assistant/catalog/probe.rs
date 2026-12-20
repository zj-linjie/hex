//! One-shot, bounded reads. Never pass an unknown flag to a legacy GUI.
use super::{App, Snapshot};
use serde::Deserialize;
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Mutex, mpsc},
    time::{Duration, SystemTime},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Update,
    Read,
}

#[derive(Deserialize)]
struct Tools {
    version: u32,
    tools: Vec<String>,
}
#[derive(Deserialize)]
struct Inventory {
    version: u32,
    apps: Vec<App>,
    shortcuts: bool,
}

type Stamp = (PathBuf, u64, SystemTime);
static CACHE: Mutex<Option<(Stamp, Vec<String>)>> = Mutex::new(None);

fn read<T: serde::de::DeserializeOwned>(exe: &Path, flag: &str) -> Result<T, Failure> {
    let mut child = crate::desktop::background_process::command(exe)
        .arg(flag)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Failure::Read)?;
    let pipe = child.stdout.take().expect("piped stdout");
    let (send, recv) = mpsc::channel();
    const LIMIT: u64 = 1024 * 1024;
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let _ = std::thread::Builder::new().spawn(move || {
        let mut data = Vec::new();
        let ok =
            pipe.take(LIMIT + 1).read_to_end(&mut data).is_ok() && data.len() <= LIMIT as usize;
        let _ = send.send(ok.then_some(data));
    });
    let data = recv
        .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
        .ok()
        .flatten();
    while data.is_some() && std::time::Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                return serde_json::from_slice(data.as_deref().unwrap_or_default())
                    .map_err(|_| Failure::Read);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            _ => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(Failure::Read)
}

fn stamp(exe: &Path) -> Result<Stamp, Failure> {
    let meta = exe.metadata().map_err(|_| Failure::Update)?;
    Ok((
        exe.to_owned(),
        meta.len(),
        meta.modified().map_err(|_| Failure::Read)?,
    ))
}

pub fn load() -> Result<Snapshot, Failure> {
    let contents = crate::app_paths::support_dir()
        .map_err(|_| Failure::Update)?
        .join("pandadive/PandaDive.app/Contents");
    load_from(&contents)
}

fn load_from(contents: &Path) -> Result<Snapshot, Failure> {
    let mut marker = [0; 2];
    if std::fs::File::open(contents.join("Resources/HexCatalogVersion"))
        .and_then(|mut f| f.read(&mut marker))
        .ok()
        != Some(1)
        || marker[0] != b'2'
    {
        return Err(Failure::Update);
    }
    let exe = contents.join("MacOS/PandaDive");
    let key = stamp(&exe)?;
    let tools = {
        let mut cache = CACHE.lock().map_err(|_| Failure::Read)?;
        if let Some((old, names)) = &*cache
            && old == &key
        {
            names.clone()
        } else {
            let reply: Tools = read(&exe, "--hex-capabilities")?;
            if reply.version != 2 {
                return Err(Failure::Update);
            }
            if reply.tools.is_empty() {
                return Err(Failure::Read);
            }
            *cache = Some((key.clone(), reply.tools.clone()));
            reply.tools
        }
    };
    let inventory: Inventory = read(&exe, "--hex-apps")?;
    if inventory.version != 2 || key != stamp(&exe)? {
        return Err(Failure::Update);
    }
    if inventory.apps.iter().any(|a| {
        a.name.trim().is_empty() || a.id.is_empty() || a.name.contains('/') || a.id.contains('/')
    }) {
        return Err(Failure::Read);
    }
    // NetEase executes inside Hex. AppleToolbox screen access belongs to
    // the companion, so a Hex preflight says nothing about that tool.
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        safe fn AXIsProcessTrusted() -> bool;
    }
    Ok(Snapshot {
        tools,
        apps: inventory.apps,
        shortcuts: inventory.shortcuts,
        ax: AXIsProcessTrusted(),
        screen: crate::meeting::screen_recording_permitted(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn pandadive_never_probes_legacy_builds_and_only_caches_tools() {
        let path = std::env::temp_dir().join(format!("hex-catalog-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("MacOS")).unwrap();
        fs::create_dir(path.join("Resources")).unwrap();
        let exe = path.join("MacOS/PandaDive");
        let calls = path.join("calls");
        fs::write(
            &exe,
            r#"#!/bin/sh
echo "$1" >> "${0%/*}/../calls"
case "$1" in
--hex-capabilities) echo '{"version":2,"tools":["system_info"]}' ;;
--hex-apps) echo '{"version":1,"apps":[],"shortcuts":false}' ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(matches!(load_from(&path), Err(Failure::Update)));
        assert!(!calls.exists());
        fs::write(path.join("Resources/HexCatalogVersion"), "2").unwrap();
        for _ in 0..2 {
            assert!(matches!(load_from(&path), Err(Failure::Update)));
        }
        assert_eq!(
            fs::read_to_string(&calls).unwrap(),
            "--hex-capabilities\n--hex-apps\n--hex-apps\n"
        );
        fs::write(&exe, "#!/bin/sh\necho bad-json\n").unwrap();
        assert!(matches!(load_from(&path), Err(Failure::Read)));
        fs::remove_dir_all(path).unwrap();
    }
}
