//! Desktop integration: menu entry, icon, and handler for magnet links / .torrent files.

use std::path::Path;
use std::process::Command;

use anyhow::Context;

use crate::settings::APP_ID;

pub const ICON_SVG: &str = include_str!("../assets/icon.svg");

pub fn install() -> anyhow::Result<()> {
    let exe = std::env::current_exe().context("cannot find own executable path")?;
    let data = dirs::data_dir().context("no XDG data directory")?;

    let icon_dir = data.join("icons/hicolor/scalable/apps");
    std::fs::create_dir_all(&icon_dir)?;
    let icon_path = icon_dir.join(format!("{APP_ID}.svg"));
    std::fs::write(&icon_path, ICON_SVG)?;

    let apps_dir = data.join("applications");
    std::fs::create_dir_all(&apps_dir)?;
    let desktop_file = apps_dir.join(format!("{APP_ID}.desktop"));
    std::fs::write(&desktop_file, desktop_entry(&exe)?)?;

    // Best effort: these tools are part of xdg-utils / desktop-file-utils.
    let mut registered = true;
    for mime in ["x-scheme-handler/magnet", "application/x-bittorrent"] {
        let ok = Command::new("xdg-mime")
            .args(["default", &format!("{APP_ID}.desktop"), mime])
            .status()
            .is_ok_and(|s| s.success());
        registered &= ok;
    }
    let _ = Command::new("update-desktop-database")
        .arg(&apps_dir)
        .status();
    let _ = Command::new("gtk-update-icon-cache")
        .args(["-q", "-t", "-f"])
        .arg(data.join("icons/hicolor"))
        .status();

    println!("Installed {}", desktop_file.display());
    println!("Installed {}", icon_path.display());
    if registered {
        println!("Registered as the default app for magnet links and .torrent files.");
    } else {
        println!(
            "Could not run xdg-mime; set the default app for magnet links in your system settings."
        );
    }
    Ok(())
}

/// Quote a path for the `Exec=` key (Desktop Entry spec, "The Exec key").
fn exec_quote(path: &Path) -> anyhow::Result<String> {
    let path = path
        .to_str()
        .context("the program's path is not valid UTF-8")?;
    if path.chars().any(char::is_control) {
        anyhow::bail!("the program's path contains control characters");
    }
    let mut out = String::from("\"");
    for c in path.chars() {
        match c {
            // Escaped inside the quotes; the backslash itself is then escaped
            // again because the whole value is a desktop-file string.
            '"' | '`' | '$' => out.push_str(&format!("\\\\{c}")),
            '\\' => out.push_str("\\\\\\\\"),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out.push('"');
    Ok(out)
}

/// The menu entry shipped in the .deb package runs `ferrent` from the PATH;
/// the per-user copy written here runs this exact executable instead.
const DESKTOP_TEMPLATE: &str = include_str!("../assets/ferrent.desktop");
const TEMPLATE_EXEC: &str = "Exec=ferrent %U";

fn desktop_entry(exe: &Path) -> anyhow::Result<String> {
    let exe = exec_quote(exe)?;
    Ok(DESKTOP_TEMPLATE.replace(TEMPLATE_EXEC, &format!("Exec={exe} %U")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::APP_NAME;

    #[test]
    fn desktop_entry_runs_this_executable() {
        assert!(DESKTOP_TEMPLATE.contains(TEMPLATE_EXEC));
        let entry = desktop_entry(Path::new("/opt/ferrent/ferrent")).unwrap();
        assert!(entry.contains("Exec=\"/opt/ferrent/ferrent\" %U\n"));
        assert!(entry.contains(&format!("Icon={APP_ID}\n")));
        assert!(entry.contains(&format!("Name={APP_NAME}\n")));
    }

    #[test]
    fn quotes_exec_paths() {
        assert_eq!(
            exec_quote(Path::new("/usr/bin/app")).unwrap(),
            "\"/usr/bin/app\""
        );
        assert_eq!(
            exec_quote(Path::new("/opt/my app/$x%")).unwrap(),
            "\"/opt/my app/\\\\$x%%\""
        );
        assert_eq!(exec_quote(Path::new("/a\\b")).unwrap(), "\"/a\\\\\\\\b\"");
        assert!(exec_quote(Path::new("/a\nb")).is_err());
    }
}
