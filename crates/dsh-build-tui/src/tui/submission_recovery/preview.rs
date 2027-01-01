//! A local preview is materialized only on explicit request. The viewer and
//! every surviving chip share the same lease. Never reopen the source path.
use super::*;
use base64::Engine as _;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::atomic::AtomicU64;
use std::time::Duration;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PreviewFile {
    path: PathBuf,
    device: u64,
    inode: u64,
}

impl Drop for PreviewFile {
    fn drop(&mut self) {
        // The viewer could have moved the file. Never clean up someone
        // else's replacement or recursively remove a directory.
        if self.owns_path() {
            let _ = fs::remove_file(&self.path);
        }
        if let Some(dir) = self.path.parent() {
            let _ = fs::remove_dir(dir);
        }
    }
}

impl PreviewFile {
    fn owns_path(&self) -> bool {
        fs::symlink_metadata(&self.path).is_ok_and(|meta| {
            meta.is_file() && meta.dev() == self.device && meta.ino() == self.inode
        })
    }

    fn acquire(chip: &mut ImageChip) -> io::Result<Arc<Self>> {
        if let Some(file) = &chip.preview
            && file.owns_path()
        {
            return Ok(file.clone());
        }
        let extension = match chip.media_type.as_str() {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/webp" => "webp",
            "image/gif" => "gif",
            _ => return Err(io::ErrorKind::InvalidData.into()),
        };
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(chip.data_b64.as_bytes())
            .map_err(|_| io::ErrorKind::InvalidData)?;
        if crate::clipboard::probe_image_dimensions(&bytes).is_none() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "dsh-build-preview-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let path = dir.join(format!("image.{extension}"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .inspect_err(|_| {
                let _ = fs::remove_dir(&dir);
            })?;
        let meta = file.metadata()?;
        let lease = Arc::new(Self {
            path,
            device: meta.dev(),
            inode: meta.ino(),
        });
        file.write_all(&bytes)?;
        file.set_permissions(fs::Permissions::from_mode(0o400))?;
        chip.preview = Some(lease.clone());
        Ok(lease)
    }

    pub(super) fn show(chip: &mut ImageChip) -> io::Result<()> {
        let file = Self::acquire(chip)?;
        #[cfg(target_os = "macos")]
        let mut viewer = {
            let mut cmd = crate::helper_env::helper("/usr/bin/qlmanage");
            cmd.arg("-p");
            cmd
        };
        #[cfg(not(target_os = "macos"))]
        let mut viewer = {
            let mut cmd = crate::helper_env::helper("xdg-open");
            for key in [
                "DISPLAY",
                "WAYLAND_DISPLAY",
                "XDG_RUNTIME_DIR",
                "XAUTHORITY",
                "DBUS_SESSION_BUS_ADDRESS",
            ] {
                if let Some(value) = std::env::var_os(key) {
                    cmd.env(key, value);
                }
            }
            cmd
        };
        let child = viewer
            .arg(&file.path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        // qlmanage blocks until the window closes. xdg-open may exit before
        // the desktop viewer has even opened the private file.
        let grace = if cfg!(target_os = "macos") {
            Duration::ZERO
        } else {
            Duration::from_secs(60)
        };
        std::thread::spawn(move || file.wait_for_viewer(child, grace));
        Ok(())
    }

    fn wait_for_viewer(self: Arc<Self>, mut child: Child, grace: Duration) {
        if child.wait().is_ok_and(|status| status.success()) && !grace.is_zero() {
            std::thread::sleep(grace);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIF: &[u8] = b"GIF89a\x01\0\x01\0";

    fn chip() -> ImageChip {
        let mut model = TimelineModel::new();
        paste::insert_image_chip_preflighted(&mut TextArea::new(), &mut model, "image/gif", GIF);
        model.image_chips.pop().unwrap()
    }

    #[test]
    fn successful_launcher_keeps_its_lease_after_the_chip_is_gone() {
        let file = PreviewFile::acquire(&mut chip()).unwrap();
        let path = file.path.clone();
        let child = std::process::Command::new("true").spawn().unwrap();
        let grace = Duration::from_millis(20);
        let start = std::time::Instant::now();
        file.wait_for_viewer(child, grace);
        assert!(start.elapsed() >= grace);
        assert!(!path.exists());
    }

    #[test]
    fn only_the_last_local_preview_reference_removes_the_file() {
        let mut first = chip();
        let viewer = PreviewFile::acquire(&mut first).unwrap();
        let path = viewer.path.clone();
        let dir = path.parent().unwrap();
        assert_eq!(fs::metadata(dir).unwrap().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o400);
        let mut saved = first.clone();
        drop(first);
        assert!(Arc::ptr_eq(
            &viewer,
            &PreviewFile::acquire(&mut saved).unwrap()
        ));
        drop(saved);
        assert_eq!(fs::read(&path).unwrap(), GIF);
        drop(viewer);
        assert!(!path.exists());
        assert!(!dir.exists());
    }

    #[test]
    fn never_open_or_delete_a_replacement_at_the_previous_path() {
        let mut chip = chip();
        let path = PreviewFile::acquire(&mut chip).unwrap().path.clone();
        let moved = path.with_extension("moved");
        fs::rename(&path, &moved).unwrap();
        fs::write(&path, b"different").unwrap();
        let new = PreviewFile::acquire(&mut chip).unwrap();
        assert_ne!(new.path, path);
        assert_eq!(fs::read(&new.path).unwrap(), GIF);
        assert_eq!(fs::read(&path).unwrap(), b"different");
        fs::remove_file(&moved).unwrap();
        fs::remove_file(&path).unwrap();
        fs::remove_dir(path.parent().unwrap()).unwrap();
    }
}
