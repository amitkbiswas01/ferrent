//! Updates from GitHub releases: find the latest release, download the .deb
//! for this machine, check its signature, and install it with apt through
//! `pkexec` (which asks for the administrator password).
//!
//! Every release file is signed in CI with an Ed25519 key (see
//! `.github/workflows/release.yml`). The matching public key is built in
//! here, so a package that was changed after signing, or that was not signed
//! with that key, is never installed.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use serde::Deserialize;

use crate::settings::{self, APP_ID};

/// Public half of the release signing key (Ed25519, hex).
const PUBLIC_KEY: &str = "e76c388112a7477f0718780fb94f453a785700fce4bc118d46dbe4be93da0ad7";

/// Where the .deb package puts the program, and dpkg's record of the package.
const INSTALLED_EXE: &str = "/usr/bin/ferrent";
const DPKG_LIST: &str = "/var/lib/dpkg/info/ferrent.list";
const PKEXEC: &str = "/usr/bin/pkexec";
const APT_GET: &str = "/usr/bin/apt-get";

const MAX_PACKAGE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_SIGNATURE_BYTES: u64 = 1024;
const MAX_NOTES_CHARS: usize = 8000;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

static RESTART: AtomicBool = AtomicBool::new(false);

/// A published release, as far as the updater cares.
#[derive(Clone, Debug)]
pub struct Release {
    /// Version without the leading "v".
    pub version: String,
    pub notes: String,
    /// The release's web page.
    pub page: String,
    /// The signed .deb for this machine, if the release has one.
    pub package: Option<Package>,
}

#[derive(Clone, Debug)]
pub struct Package {
    pub url: String,
    pub signature_url: String,
    pub size: u64,
}

impl Release {
    pub fn is_newer(&self) -> bool {
        is_newer(&self.version, CURRENT_VERSION)
    }
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

fn latest_release_url() -> String {
    // A local test server can stand in for GitHub in debug builds.
    #[cfg(debug_assertions)]
    if let Ok(url) = std::env::var("FERRENT_UPDATE_API") {
        return url;
    }
    let repo = env!("CARGO_PKG_REPOSITORY").trim_start_matches("https://github.com/");
    format!("https://api.github.com/repos/{repo}/releases/latest")
}

fn http() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("ferrent/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .build()?)
}

/// Ask GitHub for the latest release.
pub async fn check() -> anyhow::Result<Release> {
    let resp = http()?
        .get(latest_release_url())
        .header("accept", "application/vnd.github+json")
        .send()
        .await
        .context("could not reach GitHub")?;
    match resp.status().as_u16() {
        200 => {}
        404 => bail!("no release has been published yet"),
        403 | 429 => bail!("GitHub is limiting requests; try again later"),
        s => bail!("GitHub answered with HTTP {s}"),
    }
    let r: GhRelease = resp.json().await.context("unexpected answer from GitHub")?;
    Ok(release_from(r, deb_arch()))
}

fn release_from(r: GhRelease, arch: Option<&str>) -> Release {
    let version = r.tag_name.trim_start_matches('v').to_owned();
    let package = arch.and_then(|arch| {
        let suffix = format!("_{arch}.deb");
        let deb = r
            .assets
            .iter()
            .find(|a| a.name.starts_with(&format!("{APP_ID}_")) && a.name.ends_with(&suffix))?;
        let sig_name = format!("{}.sig", deb.name);
        let sig = r.assets.iter().find(|a| a.name == sig_name)?;
        Some(Package {
            url: deb.browser_download_url.clone(),
            signature_url: sig.browser_download_url.clone(),
            size: deb.size,
        })
    });
    let mut notes = plain_notes(&r.body.unwrap_or_default());
    if let Some((cut, _)) = notes.char_indices().nth(MAX_NOTES_CHARS) {
        notes.truncate(cut);
        notes.push('…');
    }
    Release {
        version,
        notes: notes.trim().to_owned(),
        page: r.html_url,
        package,
    }
}

/// Release notes are Markdown; show them as plain text.
fn plain_notes(markdown: &str) -> String {
    markdown
        .lines()
        .map(|line| {
            let line = line.trim_end();
            let indented = line.trim_start();
            let line = if let Some(item) = indented
                .strip_prefix(['*', '-'])
                .filter(|rest| rest.starts_with(' '))
            {
                format!("• {}", item.trim_start())
            } else if indented.starts_with('#') {
                indented.trim_start_matches('#').trim_start().to_owned()
            } else {
                line.to_owned()
            };
            line.replace("**", "").replace('`', "")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Debian's name for this machine's architecture.
fn deb_arch() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Some("amd64"),
        "aarch64" => Some("arm64"),
        _ => None,
    }
}

/// Compare dotted version numbers ("0.10.0" is newer than "0.9.3").
fn is_newer(latest: &str, current: &str) -> bool {
    fn parts(v: &str) -> Option<Vec<u64>> {
        // Ignore pre-release and build suffixes ("1.2.0-rc1", "1.2.0+git").
        let v = v.split(['-', '+']).next()?;
        v.split('.').map(|p| p.parse().ok()).collect()
    }
    match (parts(latest), parts(current)) {
        (Some(mut l), Some(mut c)) => {
            let n = l.len().max(c.len());
            l.resize(n, 0);
            c.resize(n, 0);
            l > c
        }
        _ => false,
    }
}

/// Whether this copy can update itself: it was installed from the .deb and
/// the system can ask for the administrator password.
pub fn can_install() -> bool {
    #[cfg(debug_assertions)]
    if std::env::var_os("FERRENT_UPDATE_API").is_some() {
        return Path::new(PKEXEC).exists();
    }
    let from_deb = Path::new(DPKG_LIST).exists()
        && std::env::current_exe()
            .and_then(|p| p.canonicalize())
            .is_ok_and(|p| p == Path::new(INSTALLED_EXE));
    from_deb && Path::new(PKEXEC).exists() && Path::new(APT_GET).exists()
}

/// Download the package and its signature, check the signature, and save
/// the package to a private folder. `done` counts downloaded bytes.
pub async fn download(pkg: &Package, done: &AtomicU64) -> anyhow::Result<PathBuf> {
    let client = http()?;
    let signature = fetch(&client, &pkg.signature_url, MAX_SIGNATURE_BYTES, None).await?;
    let bytes = fetch(&client, &pkg.url, MAX_PACKAGE_BYTES, Some(done)).await?;
    verify(&bytes, &signature)?;

    let dir = settings::paths::data_dir().join("update");
    settings::create_private_dir(&dir)?;
    let path = dir.join(format!("{APP_ID}-update.deb"));
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).context("could not replace the old download"),
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .with_context(|| format!("could not save {}", path.display()))?;
    f.write_all(&bytes)?;
    f.sync_all()?;
    Ok(path)
}

async fn fetch(
    client: &reqwest::Client,
    url: &str,
    limit: u64,
    done: Option<&AtomicU64>,
) -> anyhow::Result<Vec<u8>> {
    let mut resp = client
        .get(url)
        .send()
        .await
        .context("download failed")?
        .error_for_status()
        .context("download failed")?;
    if resp.content_length().is_some_and(|n| n > limit) {
        bail!("download is larger than expected");
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.context("download failed")? {
        if (buf.len() + chunk.len()) as u64 > limit {
            bail!("download is larger than expected");
        }
        buf.extend_from_slice(&chunk);
        if let Some(d) = done {
            d.store(buf.len() as u64, Ordering::Relaxed);
        }
    }
    Ok(buf)
}

fn verify(data: &[u8], signature: &[u8]) -> anyhow::Result<()> {
    verify_with(&public_key(), data, signature)
}

fn verify_with(key: &[u8], data: &[u8], signature: &[u8]) -> anyhow::Result<()> {
    use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
    UnparsedPublicKey::new(&ED25519, key)
        .verify(data, signature)
        .map_err(|_| {
            anyhow!("the download is not signed by the Ferrent release key; not installing it")
        })
}

fn public_key() -> Vec<u8> {
    (0..PUBLIC_KEY.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&PUBLIC_KEY[i..i + 2], 16).expect("valid hex key"))
        .collect()
}

/// Install a downloaded package. Blocks until apt is done; `pkexec` shows
/// the system's password prompt first.
pub fn install(package: &Path) -> anyhow::Result<()> {
    // Tests in debug builds swap in a stand-in, so no real prompt appears.
    #[cfg(debug_assertions)]
    let pkexec = std::env::var("FERRENT_UPDATE_PKEXEC").unwrap_or_else(|_| PKEXEC.into());
    #[cfg(not(debug_assertions))]
    let pkexec = PKEXEC;
    let out = Command::new(pkexec)
        .arg(APT_GET)
        .args(["install", "-y"])
        .arg(package)
        .output()
        .context("could not run pkexec")?;
    let result = match out.status.code() {
        Some(0) => Ok(()),
        // pkexec: 126 = the password prompt was dismissed, 127 = not allowed.
        Some(126) => Err(anyhow!("cancelled: the password prompt was closed")),
        Some(127) => Err(anyhow!(
            "could not get permission to install ({})",
            last_line(&out.stderr)
        )),
        _ => Err(anyhow!("apt-get failed: {}", last_line(&out.stderr))),
    };
    let _ = std::fs::remove_file(package);
    result
}

fn last_line(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("no details")
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(300)
        .collect()
}

/// Ask for the new version to be started once the window has closed.
pub fn request_restart() {
    RESTART.store(true, Ordering::Relaxed);
}

/// After the app has shut down: start the newly installed version in place
/// of this process. Returns only on failure.
pub fn restart_if_requested() -> anyhow::Result<()> {
    if !RESTART.load(Ordering::Relaxed) {
        return Ok(());
    }
    use std::os::unix::process::CommandExt;
    let err = Command::new(INSTALLED_EXE).exec();
    Err(anyhow!("could not start the new version: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(is_newer("0.1.1", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0", "0.99.0"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
        assert!(!is_newer("1.0.0-rc1", "1.0.0"));
        assert!(!is_newer("garbage", "0.1.0"));
    }

    #[test]
    fn release_key_checks_signatures() {
        assert_eq!(public_key().len(), 32);
        // Signed with the release key: printf 'ferrent update signature test\n'
        let msg = b"ferrent update signature test\n";
        let sig_hex = "a8dc4a1c4da450286319dafa2b34891ace5bd560f4f3227fcbd9ae7a6a332d5a\
                       defe5c64632aac68154ec2f4fa4ffc79c9b21a60592efc52f01e63cc21023304";
        let sig: Vec<u8> = (0..sig_hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&sig_hex[i..i + 2], 16).unwrap())
            .collect();
        assert!(verify(msg, &sig).is_ok());
        assert!(verify(b"ferrent update signature test!", &sig).is_err());
        let mut bad = sig.clone();
        bad[0] ^= 1;
        assert!(verify(msg, &bad).is_err());
        assert!(verify(msg, &[]).is_err());
    }

    fn asset(name: &str) -> GhAsset {
        GhAsset {
            name: name.into(),
            browser_download_url: format!("https://example.org/{name}"),
            size: 10,
        }
    }

    #[test]
    fn picks_the_signed_package_for_this_machine() {
        let gh = |assets: Vec<GhAsset>| GhRelease {
            tag_name: "v0.2.0".into(),
            body: Some("Notes\r\nmore".into()),
            html_url: "https://example.org/r".into(),
            assets,
        };
        let r = release_from(
            gh(vec![
                asset("ferrent_0.2.0-1_arm64.deb"),
                asset("ferrent_0.2.0-1_arm64.deb.sig"),
                asset("ferrent_0.2.0-1_amd64.deb"),
                asset("ferrent_0.2.0-1_amd64.deb.sig"),
            ]),
            Some("amd64"),
        );
        assert_eq!(r.version, "0.2.0");
        assert_eq!(r.notes, "Notes\nmore");
        assert_eq!(
            plain_notes("## What's Changed\r\n* Fix `x` by **me**\n- two\n\n*emph* text"),
            "What's Changed\n• Fix x by me\n• two\n\n*emph* text"
        );
        let p = r.package.unwrap();
        assert!(p.url.ends_with("ferrent_0.2.0-1_amd64.deb"));
        assert!(p.signature_url.ends_with("ferrent_0.2.0-1_amd64.deb.sig"));

        // No signature: no package to install.
        let r = release_from(gh(vec![asset("ferrent_0.2.0-1_amd64.deb")]), Some("amd64"));
        assert!(r.package.is_none());
        // Unknown machine: nothing either.
        let r = release_from(gh(vec![asset("ferrent_0.2.0-1_amd64.deb")]), None);
        assert!(r.package.is_none());
    }
}
