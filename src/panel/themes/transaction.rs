use super::{Error, FileChange, path_error};
use crate::panel::i18n::{message as tr_format, text as tr};
use gtk::glib;
use std::{
    collections::HashSet,
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

struct Original {
    path: PathBuf,
    contents: Option<Vec<u8>>,
    mode: u32,
}

impl Original {
    fn read(path: &Path) -> Result<Self, Error> {
        let path = match fs::symlink_metadata(path) {
            Ok(info) if info.is_symlink() => path
                .canonicalize()
                .map_err(|error| path_error(tr("could-not-resolve-the-link"), path, error))?,
            Ok(_) => path.to_owned(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => path.to_owned(),
            Err(error) => return Err(path_error(tr("could-not-check"), path, error)),
        };
        let (contents, mode) = match fs::metadata(&path) {
            Ok(info) if info.is_file() => (
                Some(
                    fs::read(&path)
                        .map_err(|error| path_error(tr("could-not-read-2"), &path, error))?,
                ),
                info.permissions().mode() & 0o777,
            ),
            Ok(_) => {
                return Err(tr_format(
                    "expected-a-regular-file",
                    &[("a1", format!("{}", path.display()))],
                )
                .into());
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => (None, 0o644),
            Err(error) => return Err(path_error(tr("could-not-check"), &path, error)),
        };
        Ok(Self {
            path,
            contents,
            mode,
        })
    }

    fn restore(&self) -> Result<(), Error> {
        if let Some(contents) = &self.contents {
            write(&self.path, contents, self.mode)
        } else {
            match fs::remove_file(&self.path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error.into()),
            }
        }
    }
}

fn ensure_parent(path: &Path) -> Result<(), Error> {
    if let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .map_err(|error| path_error(tr("could-not-create-directory"), parent, error))?;
    }
    Ok(())
}

fn write(path: &Path, contents: &[u8], mode: u32) -> Result<(), Error> {
    ensure_parent(path)?;
    glib::file_set_contents(path, contents)
        .map_err(|error| path_error(tr("could-not-write"), path, error))?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|error| path_error(tr("could-not-preserve-file-permissions"), path, error))?;
    Ok(())
}

fn write_optional(original: &Original, contents: &str) -> Result<(), Error> {
    ensure_parent(&original.path)?;
    // A failed write must leave the original intact so the other targets can commit.
    glib::file_set_contents_full(
        &original.path,
        contents.as_bytes(),
        glib::FileSetContentsFlags::CONSISTENT,
        original.mode as i32,
    )
    .map_err(|error| path_error(tr("could-not-write"), &original.path, error))
}

pub(super) fn install(
    files: &[FileChange],
    optional: Option<&FileChange>,
    panel_config: &Path,
    finish: impl FnOnce() -> Result<(), Error>,
) -> Result<Option<Error>, Error> {
    let originals = files
        .iter()
        .map(|(path, _)| Original::read(path))
        .collect::<Result<Vec<_>, _>>()?;
    let panel = Original::read(panel_config)?;
    let mut paths = HashSet::new();
    let mut check_path = |original: &Original| -> Result<(), Error> {
        if paths.insert(original.path.clone()) {
            Ok(())
        } else {
            Err(tr_format(
                "multiple-settings-refer-to-the-same-file",
                &[("a1", format!("{}", original.path.display()))],
            )
            .into())
        }
    };
    for original in originals.iter().chain([&panel]) {
        check_path(original)?;
    }
    let mut optional_error = None;
    let optional = optional.and_then(|(path, contents)| {
        match Original::read(path).and_then(|original| {
            check_path(&original)?;
            Ok(original)
        }) {
            Ok(original) => Some((original, contents)),
            Err(error) => {
                optional_error = Some(error);
                None
            }
        }
    });
    let mut attempted = Vec::new();
    let applied = (|| {
        for ((_, contents), original) in files.iter().zip(&originals) {
            attempted.push(original);
            write(&original.path, contents.as_bytes(), original.mode)?;
        }
        if let Some((original, contents)) = &optional {
            match write_optional(original, contents) {
                Ok(()) => attempted.push(original),
                Err(error) => optional_error = Some(error),
            }
        }
        attempted.push(&panel);
        finish()
            .map_err(|error| path_error(tr("could-not-save-panel-settings"), panel_config, error))
    })();
    if let Err(error) = applied {
        let mut failures = Vec::new();
        for original in attempted.into_iter().rev() {
            if let Err(error) = original.restore() {
                failures.push(format!("{} · {error}", original.path.display()));
            }
        }
        let suffix = if failures.is_empty() {
            tr("changes-reverted").into()
        } else {
            tr_format(
                "some-files-could-not-be-restored",
                &[("a1", format!("{}", failures.join("; ")))],
            )
        };
        return Err(format!("{error}. {suffix}").into());
    }
    Ok(optional_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollback_restores_files_without_saving_a_backup() {
        let temp = std::env::temp_dir().join(format!(
            "labwc-theme-test-{}-{}",
            std::process::id(),
            glib::monotonic_time()
        ));
        let config = temp.join("config");
        fs::create_dir_all(&config).unwrap();
        let css = config.join("gtk.css");
        let new = config.join("new.conf");
        let panel_config = config.join("panel.ini");
        fs::write(&css, "original").unwrap();
        fs::write(&panel_config, "settings").unwrap();
        let result = install(
            &[
                (css.clone(), "new css".into()),
                (new.clone(), "new data".into()),
            ],
            None,
            &panel_config,
            || {
                fs::write(&panel_config, "partial").unwrap();
                Err("simulated failure".into())
            },
        );
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&css).unwrap(), "original");
        assert_eq!(fs::read_to_string(panel_config).unwrap(), "settings");
        assert!(!new.exists());
        assert_eq!(fs::read_dir(&temp).unwrap().count(), 1);
        fs::remove_dir_all(temp).unwrap();
    }
}
