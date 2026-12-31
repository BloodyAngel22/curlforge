//! Установка, обнаружение и удаление локальных внешних адаптеров CurlForge.
//!
//! Источником истины является файловая система (`$XDG_DATA_HOME/curlforge/adapters/`).
//! Для MVP символические ссылки и специальные файлы (FIFO, сокеты, устройства) внутри
//! пакета адаптера запрещены, чтобы исключить циклические ссылки и выход за пределы каталога.
//! Обнаружение выполняется только по явному запросу пользователя и никогда не запускает программы.

use std::fmt;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use uuid::Uuid;

use super::adapter_protocol::{
    AdapterManifest, AdapterStatus, MANIFEST_FILENAME, load_manifest_from_dir,
    resolve_adapter_executable, validate_adapter_id,
};
use super::storage::{StorageError, default_data_dir, ensure_private_dir};

/// Возвращает стандартный управляемый каталог адаптеров по XDG.
pub fn default_adapters_dir() -> Result<PathBuf, StorageError> {
    Ok(default_data_dir()?.join("adapters"))
}

/// Запись об одном адаптере, найденном в управляемом каталоге.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledAdapter {
    pub id: String,
    pub dir_path: PathBuf,
    pub manifest: Option<AdapterManifest>,
    pub resolved_command: Option<PathBuf>,
    pub status: AdapterStatus,
}

impl InstalledAdapter {
    /// Возвращает отображаемое название адаптера (из манифеста или имя каталога).
    pub fn display_name(&self) -> &str {
        self.manifest
            .as_ref()
            .map(|m| m.name.as_str())
            .unwrap_or(&self.id)
    }

    /// Возвращает `true`, если адаптер можно запускать для преобразования данных.
    pub fn is_ready(&self) -> bool {
        self.status.is_ready() && self.manifest.is_some() && self.resolved_command.is_some()
    }
}

/// Предварительная информация об адаптере перед подтверждением установки.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallPreview {
    pub source_dir: PathBuf,
    pub manifest: AdapterManifest,
    pub existing_version: Option<String>,
}

/// Ошибка установки, проверки или удаления адаптера.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterInstallError {
    SourceNotFound(String),
    InvalidManifest(String),
    UnsupportedProtocol {
        found: u32,
        supported: u32,
    },
    ExecutableMissing(String),
    NotExecutable(String),
    AlreadyInstalled {
        id: String,
        existing_version: String,
    },
    UnsafePath(String),
    CopyFailed(String),
    NotFound(String),
    Io(String),
}

impl fmt::Display for AdapterInstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SourceNotFound(msg)
            | Self::InvalidManifest(msg)
            | Self::ExecutableMissing(msg)
            | Self::NotExecutable(msg)
            | Self::UnsafePath(msg)
            | Self::CopyFailed(msg)
            | Self::NotFound(msg)
            | Self::Io(msg) => f.write_str(msg),
            Self::UnsupportedProtocol { found, supported } => write!(
                f,
                "Adapter protocol version {found} is not supported (expected {supported})."
            ),
            Self::AlreadyInstalled {
                id,
                existing_version,
            } => write!(
                f,
                "Adapter '{id}' (version {existing_version}) is already installed. Confirm replacement to update it."
            ),
        }
    }
}

impl std::error::Error for AdapterInstallError {}

/// Сканирует управляемый каталог адаптеров без запуска каких-либо программ.
/// Некорректный или повреждённый каталог одного адаптера не мешает обнаружению остальных.
pub fn discover_adapters(adapters_dir: &Path) -> Vec<InstalledAdapter> {
    let Ok(entries) = fs::read_dir(adapters_dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        // Пропускаем служебные временные каталоги установки/отката.
        if name_str.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_dir() {
            continue;
        }
        found.push(inspect_installed_dir(name_str, &path));
    }
    found.sort_by(|a, b| {
        a.display_name()
            .to_ascii_lowercase()
            .cmp(&b.display_name().to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    found
}

fn inspect_installed_dir(dir_name: &str, dir_path: &Path) -> InstalledAdapter {
    match load_manifest_from_dir(dir_path) {
        Err(err) => InstalledAdapter {
            id: dir_name.to_string(),
            dir_path: dir_path.to_path_buf(),
            manifest: None,
            resolved_command: None,
            status: err.into_status(),
        },
        Ok(manifest) => {
            if manifest.id.as_str() != dir_name {
                return InstalledAdapter {
                    id: dir_name.to_string(),
                    dir_path: dir_path.to_path_buf(),
                    manifest: Some(manifest.clone()),
                    resolved_command: None,
                    status: AdapterStatus::InvalidManifest(format!(
                        "Manifest id '{}' does not match directory name '{dir_name}'.",
                        manifest.id
                    )),
                };
            }
            match resolve_adapter_executable(dir_path, &manifest.command) {
                Ok(cmd_path) => InstalledAdapter {
                    id: manifest.id.to_string(),
                    dir_path: dir_path.to_path_buf(),
                    manifest: Some(manifest),
                    resolved_command: Some(cmd_path),
                    status: AdapterStatus::Ready,
                },
                Err(status) => InstalledAdapter {
                    id: manifest.id.to_string(),
                    dir_path: dir_path.to_path_buf(),
                    manifest: Some(manifest),
                    resolved_command: None,
                    status,
                },
            }
        }
    }
}

/// Читает и статически проверяет источник установки (каталог или путь к `adapter.json`).
/// Отклоняет символические ссылки и специальные файлы внутри пакета. Никогда не запускает адаптер.
pub fn inspect_install_source(
    source_path: &Path,
    adapters_dir: &Path,
) -> Result<InstallPreview, AdapterInstallError> {
    let source_dir = resolve_source_dir(source_path)?;
    // Проверяем отсутствие символических ссылок и спецфайлов до копирования.
    validate_package_entries(&source_dir)?;

    let manifest = load_manifest_from_dir(&source_dir).map_err(|err| match err {
        super::adapter_protocol::ManifestError::Invalid(msg) => {
            AdapterInstallError::InvalidManifest(msg)
        }
        super::adapter_protocol::ManifestError::UnsupportedProtocol { found, supported } => {
            AdapterInstallError::UnsupportedProtocol { found, supported }
        }
    })?;

    match resolve_adapter_executable(&source_dir, &manifest.command) {
        Ok(_) => {}
        Err(AdapterStatus::InvalidManifest(msg)) => {
            return Err(AdapterInstallError::InvalidManifest(msg));
        }
        Err(AdapterStatus::ExecutableMissing(msg)) => {
            return Err(AdapterInstallError::ExecutableMissing(msg));
        }
        Err(AdapterStatus::NotExecutable(msg)) => {
            return Err(AdapterInstallError::NotExecutable(msg));
        }
        Err(AdapterStatus::UnsupportedProtocol { found, supported }) => {
            return Err(AdapterInstallError::UnsupportedProtocol { found, supported });
        }
        Err(AdapterStatus::Ready) => {}
    }

    let existing_version = find_existing_version(adapters_dir, manifest.id.as_str());
    Ok(InstallPreview {
        source_dir,
        manifest,
        existing_version,
    })
}

fn resolve_source_dir(source_path: &Path) -> Result<PathBuf, AdapterInstallError> {
    let meta = fs::symlink_metadata(source_path).map_err(|err| {
        AdapterInstallError::SourceNotFound(format!(
            "Path '{}' is not accessible: {err}",
            source_path.display()
        ))
    })?;
    if meta.file_type().is_symlink() {
        return Err(AdapterInstallError::UnsafePath(
            "Adapter source path cannot be a symbolic link.".to_string(),
        ));
    }
    if meta.file_type().is_dir() {
        return Ok(source_path.to_path_buf());
    }
    if meta.file_type().is_file()
        && source_path.file_name().and_then(|n| n.to_str()) == Some(MANIFEST_FILENAME)
        && let Some(parent) = source_path.parent()
    {
        return Ok(parent.to_path_buf());
    }
    Err(AdapterInstallError::InvalidManifest(format!(
        "Select an adapter directory or an '{MANIFEST_FILENAME}' file."
    )))
}

fn find_existing_version(adapters_dir: &Path, id: &str) -> Option<String> {
    let target = adapters_dir.join(id);
    if !target.is_dir() {
        return None;
    }
    match load_manifest_from_dir(&target) {
        Ok(m) => Some(m.version),
        Err(_) => Some("unknown".to_string()),
    }
}

/// Проверяет, что управляемый каталог и исходный пакет не вложены друг в друга.
fn validate_directory_disjointness(
    canonical_source: &Path,
    canonical_root: &Path,
    target_dir: &Path,
) -> Result<(), AdapterInstallError> {
    if target_dir.parent() != Some(canonical_root) {
        return Err(AdapterInstallError::UnsafePath(
            "Target adapter path escapes the managed adapters directory.".to_string(),
        ));
    }
    if canonical_source == target_dir {
        return Err(AdapterInstallError::UnsafePath(
            "Cannot install an adapter from its own managed directory.".to_string(),
        ));
    }
    if canonical_root.starts_with(canonical_source) {
        return Err(AdapterInstallError::UnsafePath(
            "Managed adapters directory (and staging directory) cannot be inside the source adapter directory."
                .to_string(),
        ));
    }
    if canonical_source.starts_with(target_dir) {
        return Err(AdapterInstallError::UnsafePath(
            "Source adapter directory cannot be inside the target installation directory."
                .to_string(),
        ));
    }
    Ok(())
}

/// Копирует проверенный адаптер в управляемый каталог атомарно через временный staging-каталог.
///
/// Гарантии:
/// - символические ссылки и специальные файлы в пакете отклоняются до и во время копирования;
/// - staging-каталог не может оказаться внутри исходного каталога;
/// - при ошибке копирования staging-каталог удаляется;
/// - при сбое замены восстанавливается предыдущая рабочая версия адаптера.
pub fn install_adapter(
    source_path: &Path,
    adapters_dir: &Path,
    replace_existing: bool,
) -> Result<InstalledAdapter, AdapterInstallError> {
    install_adapter_inner(source_path, adapters_dir, replace_existing, false)
}

fn install_adapter_inner(
    source_path: &Path,
    adapters_dir: &Path,
    replace_existing: bool,
    simulate_final_rename_failure: bool,
) -> Result<InstalledAdapter, AdapterInstallError> {
    let preview = inspect_install_source(source_path, adapters_dir)?;
    let id_str = preview.manifest.id.as_str();
    validate_adapter_id(id_str).map_err(AdapterInstallError::UnsafePath)?;

    if let Some(existing_ver) = &preview.existing_version
        && !replace_existing
    {
        return Err(AdapterInstallError::AlreadyInstalled {
            id: id_str.to_string(),
            existing_version: existing_ver.clone(),
        });
    }

    // Если каталог адаптеров уже существует, запрещаем, чтобы он сам был символической ссылкой.
    if let Ok(meta) = fs::symlink_metadata(adapters_dir)
        && meta.file_type().is_symlink()
    {
        return Err(AdapterInstallError::UnsafePath(
            "Managed adapters directory cannot be a symbolic link.".to_string(),
        ));
    }
    ensure_private_dir(adapters_dir).map_err(|e| AdapterInstallError::Io(e.to_string()))?;

    let canonical_root = fs::canonicalize(adapters_dir)
        .map_err(|e| AdapterInstallError::Io(format!("Cannot access adapters directory: {e}")))?;
    let canonical_source = fs::canonicalize(&preview.source_dir)
        .map_err(|e| AdapterInstallError::SourceNotFound(format!("Cannot access source: {e}")))?;
    let target_dir = canonical_root.join(id_str);

    validate_directory_disjointness(&canonical_source, &canonical_root, &target_dir)?;

    let nonce = Uuid::new_v4();
    let staging_dir = canonical_root.join(format!(".install-{id_str}-{nonce}"));
    if staging_dir.starts_with(&canonical_source) {
        return Err(AdapterInstallError::UnsafePath(
            "Staging directory cannot be inside the source adapter directory.".to_string(),
        ));
    }

    if let Err(err) = copy_dir_safe(&canonical_source, &staging_dir) {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(err);
    }

    // Повторно проверяем уже скопированный staging-каталог без запуска адаптера.
    let staged_check = inspect_installed_dir(id_str, &staging_dir);
    if !staged_check.is_ready() {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(AdapterInstallError::CopyFailed(
            staged_check
                .status
                .detail()
                .unwrap_or_else(|| "Staged adapter failed verification.".to_string()),
        ));
    }

    let backup_dir = canonical_root.join(format!(".backup-{id_str}-{nonce}"));
    let had_existing = fs::symlink_metadata(&target_dir).is_ok();
    if had_existing && let Err(err) = fs::rename(&target_dir, &backup_dir) {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(AdapterInstallError::Io(format!(
            "Failed to prepare replacement for '{id_str}': {err}"
        )));
    }

    let finalize_res = if simulate_final_rename_failure {
        Err(std::io::Error::other("simulated rename failure"))
    } else {
        fs::rename(&staging_dir, &target_dir)
    };

    if let Err(err) = finalize_res {
        if had_existing {
            let _ = fs::rename(&backup_dir, &target_dir);
        }
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(AdapterInstallError::Io(format!(
            "Failed to finalize installation of '{id_str}': {err}"
        )));
    }

    if had_existing {
        let _ = fs::remove_dir_all(&backup_dir);
    }

    Ok(inspect_installed_dir(id_str, &target_dir))
}

/// Удаляет ТОЛЬКО управляемый каталог указанного адаптера.
/// Не затрагивает SQLite, импортированные запросы, профили, историю или секреты.
pub fn remove_adapter(adapters_dir: &Path, id: &str) -> Result<(), AdapterInstallError> {
    validate_adapter_id(id).map_err(AdapterInstallError::UnsafePath)?;
    if !adapters_dir.exists() {
        return Err(AdapterInstallError::NotFound(format!(
            "Adapter '{id}' is not installed."
        )));
    }
    if let Ok(meta) = fs::symlink_metadata(adapters_dir)
        && meta.file_type().is_symlink()
    {
        return Err(AdapterInstallError::UnsafePath(
            "Managed adapters directory cannot be a symbolic link.".to_string(),
        ));
    }
    let canonical_root = fs::canonicalize(adapters_dir)
        .map_err(|e| AdapterInstallError::Io(format!("Cannot access adapters directory: {e}")))?;
    let target = canonical_root.join(id);
    let meta = match fs::symlink_metadata(&target) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(AdapterInstallError::NotFound(format!(
                "Adapter '{id}' is not installed."
            )));
        }
        Err(err) => return Err(AdapterInstallError::Io(err.to_string())),
    };
    if meta.file_type().is_symlink() {
        return Err(AdapterInstallError::UnsafePath(
            "Refusing to remove a symlink from the managed adapters directory.".to_string(),
        ));
    }
    if target.parent() != Some(&canonical_root) {
        return Err(AdapterInstallError::UnsafePath(
            "Adapter path escapes the managed adapters directory.".to_string(),
        ));
    }
    fs::remove_dir_all(&target)
        .map_err(|err| AdapterInstallError::Io(format!("Failed to remove adapter '{id}': {err}")))
}

/// Рекурсивно проверяет, что пакет содержит ТОЛЬКО обычные файлы и каталоги (без симлинков и спецфайлов).
fn validate_package_entries(dir: &Path) -> Result<(), AdapterInstallError> {
    let entries = fs::read_dir(dir)
        .map_err(|e| AdapterInstallError::CopyFailed(format!("Cannot read directory: {e}")))?;
    for entry in entries {
        let entry = entry
            .map_err(|e| AdapterInstallError::CopyFailed(format!("Directory entry error: {e}")))?;
        let path = entry.path();
        let sym_meta = fs::symlink_metadata(&path).map_err(|e| {
            AdapterInstallError::CopyFailed(format!("Cannot inspect '{}': {e}", path.display()))
        })?;
        let ft = sym_meta.file_type();
        if ft.is_symlink() {
            return Err(AdapterInstallError::UnsafePath(format!(
                "Symbolic links are not allowed in adapter packages: '{}'.",
                path.display()
            )));
        }
        if ft.is_dir() {
            validate_package_entries(&path)?;
        } else if !ft.is_file() {
            return Err(AdapterInstallError::UnsafePath(format!(
                "Special files (FIFO, socket, device) are not allowed in adapter packages: '{}'.",
                path.display()
            )));
        }
    }
    Ok(())
}

/// Рекурсивно копирует каталог адаптера, запрещая символические ссылки и специальные файлы.
fn copy_dir_safe(current_src: &Path, dst: &Path) -> Result<(), AdapterInstallError> {
    fs::create_dir_all(dst)
        .map_err(|e| AdapterInstallError::CopyFailed(format!("Cannot create directory: {e}")))?;
    let entries = fs::read_dir(current_src)
        .map_err(|e| AdapterInstallError::CopyFailed(format!("Cannot read directory: {e}")))?;
    for entry in entries {
        let entry = entry
            .map_err(|e| AdapterInstallError::CopyFailed(format!("Directory entry error: {e}")))?;
        let file_name = entry.file_name();
        let src_path = entry.path();
        let dst_path = dst.join(&file_name);
        let sym_meta = fs::symlink_metadata(&src_path).map_err(|e| {
            AdapterInstallError::CopyFailed(format!("Cannot inspect '{}': {e}", src_path.display()))
        })?;
        let ft = sym_meta.file_type();

        if ft.is_symlink() {
            return Err(AdapterInstallError::UnsafePath(format!(
                "Symbolic links are not allowed in adapter packages: '{}'.",
                src_path.display()
            )));
        }
        if ft.is_dir() {
            copy_dir_safe(&src_path, &dst_path)?;
        } else if ft.is_file() {
            copy_file_with_mode(&src_path, &dst_path, sym_meta.permissions().mode())?;
        } else {
            return Err(AdapterInstallError::UnsafePath(format!(
                "Special files (FIFO, socket, device) are not allowed in adapter packages: '{}'.",
                src_path.display()
            )));
        }
    }
    Ok(())
}

fn copy_file_with_mode(src: &Path, dst: &Path, mode: u32) -> Result<(), AdapterInstallError> {
    fs::copy(src, dst).map_err(|e| {
        AdapterInstallError::CopyFailed(format!("Failed to copy '{}': {e}", src.display()))
    })?;
    fs::set_permissions(dst, fs::Permissions::from_mode(mode & 0o777)).map_err(|e| {
        AdapterInstallError::CopyFailed(format!(
            "Failed to set permissions on '{}': {e}",
            dst.display()
        ))
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::*;

    fn make_temp(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("curlforge-mgr-{prefix}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn write_adapter_pkg(dir: &Path, id: &str, name: &str, version: &str, proto: u32) {
        fs::create_dir_all(dir).expect("pkg dir");
        let manifest = format!(
            r#"{{
                "id": "{id}",
                "name": "{name}",
                "version": "{version}",
                "protocol_version": {proto},
                "description": "Synthetic test adapter",
                "command": "./run.sh"
            }}"#
        );
        fs::write(dir.join(MANIFEST_FILENAME), manifest).expect("manifest");
        let exe = dir.join("run.sh");
        fs::write(&exe, "#!/bin/sh\necho '{}'\n").expect("exe");
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).expect("chmod");
    }

    #[test]
    fn installs_replaces_discovers_and_removes_adapter() {
        let root = make_temp("lifecycle");
        let src_v1 = root.join("src-v1");
        let src_v2 = root.join("src-v2");
        let managed = root.join("managed");
        write_adapter_pkg(&src_v1, "demo", "Demo", "1.0.0", 1);
        write_adapter_pkg(&src_v2, "demo", "Demo", "2.0.0", 1);

        let installed = install_adapter(&src_v1, &managed, false).expect("install v1");
        assert!(installed.is_ready());
        assert_eq!(installed.manifest.as_ref().unwrap().version, "1.0.0");
        let installed_mode = fs::metadata(installed.dir_path.join("run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(installed_mode & 0o111, 0, "execute bit must be preserved");

        assert!(matches!(
            install_adapter(&src_v2, &managed, false),
            Err(AdapterInstallError::AlreadyInstalled { ref id, ref existing_version })
                if id == "demo" && existing_version == "1.0.0"
        ));

        let replaced = install_adapter(&src_v2, &managed, true).expect("replace v2");
        assert_eq!(replaced.manifest.as_ref().unwrap().version, "2.0.0");

        let list = discover_adapters(&managed);
        assert_eq!(list.len(), 1);
        assert!(list[0].is_ready());
        assert_eq!(list[0].manifest.as_ref().unwrap().version, "2.0.0");

        remove_adapter(&managed, "demo").expect("remove");
        assert!(discover_adapters(&managed).is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_all_symlinks_including_self_parent_cycles_and_internal_files() {
        let root = make_temp("symlinks");
        let managed = root.join("managed");

        // 1. Ссылка на собственный каталог.
        let self_src = root.join("self-src");
        write_adapter_pkg(&self_src, "selfsym", "Self", "1.0.0", 1);
        std::os::unix::fs::symlink(&self_src, self_src.join("loop")).unwrap();
        assert!(matches!(
            install_adapter(&self_src, &managed, false),
            Err(AdapterInstallError::UnsafePath(_))
        ));
        assert!(!managed.join("selfsym").exists());

        // 2. Ссылка на родительский каталог.
        let parent_src = root.join("parent-src");
        write_adapter_pkg(&parent_src, "parentsym", "Parent", "1.0.0", 1);
        std::os::unix::fs::symlink("..", parent_src.join("up")).unwrap();
        assert!(matches!(
            install_adapter(&parent_src, &managed, false),
            Err(AdapterInstallError::UnsafePath(_))
        ));

        // 3. Циклические ссылки между двумя подкаталогами.
        let cycle_src = root.join("cycle-src");
        write_adapter_pkg(&cycle_src, "cyclesym", "Cycle", "1.0.0", 1);
        fs::create_dir_all(cycle_src.join("a")).unwrap();
        fs::create_dir_all(cycle_src.join("b")).unwrap();
        std::os::unix::fs::symlink("../b", cycle_src.join("a/to_b")).unwrap();
        std::os::unix::fs::symlink("../a", cycle_src.join("b/to_a")).unwrap();
        assert!(matches!(
            install_adapter(&cycle_src, &managed, false),
            Err(AdapterInstallError::UnsafePath(_))
        ));

        // 4. Ссылка на внешний файл.
        let outside = root.join("outside.txt");
        fs::write(&outside, "secret").unwrap();
        let ext_src = root.join("ext-src");
        write_adapter_pkg(&ext_src, "extsym", "Ext", "1.0.0", 1);
        std::os::unix::fs::symlink(&outside, ext_src.join("leak.txt")).unwrap();
        assert!(matches!(
            install_adapter(&ext_src, &managed, false),
            Err(AdapterInstallError::UnsafePath(_))
        ));

        // 5. Ссылка на внутренний обычный файл.
        let inner_src = root.join("inner-src");
        write_adapter_pkg(&inner_src, "innersym", "Inner", "1.0.0", 1);
        fs::write(inner_src.join("data.txt"), "ok").unwrap();
        std::os::unix::fs::symlink("data.txt", inner_src.join("alias.txt")).unwrap();
        assert!(matches!(
            install_adapter(&inner_src, &managed, false),
            Err(AdapterInstallError::UnsafePath(_))
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_staging_inside_source_special_files_and_preserves_old_version_on_replace_failure() {
        let root = make_temp("safety");

        // 1. Управляемый каталог (и staging) внутри исходного каталога.
        let src = root.join("src");
        write_adapter_pkg(&src, "nested", "Nested", "1.0.0", 1);
        let managed_inside = src.join("managed");
        assert!(matches!(
            install_adapter(&src, &managed_inside, false),
            Err(AdapterInstallError::UnsafePath(_))
        ));

        // 2. Специальный файл (Unix socket) внутри пакета отклоняется.
        let sock_src = root.join("sock-src");
        write_adapter_pkg(&sock_src, "sock", "Sock", "1.0.0", 1);
        let _listener = UnixListener::bind(sock_src.join("ctrl.sock")).expect("bind sock");
        let managed = root.join("managed");
        assert!(matches!(
            install_adapter(&sock_src, &managed, false),
            Err(AdapterInstallError::UnsafePath(_))
        ));
        assert!(!managed.join("sock").exists());

        // 3. Ошибка на финальном шаге замены оставляет рабочую версию v1 нетронутой.
        let v1 = root.join("v1");
        let v2 = root.join("v2");
        write_adapter_pkg(&v1, "demo", "Demo", "1.0.0", 1);
        write_adapter_pkg(&v2, "demo", "Demo", "2.0.0", 1);
        install_adapter(&v1, &managed, false).expect("install v1");

        let err = install_adapter_inner(&v2, &managed, true, true).unwrap_err();
        assert!(matches!(err, AdapterInstallError::Io(_)));
        let list = discover_adapters(&managed);
        assert_eq!(list.len(), 1);
        assert!(list[0].is_ready());
        assert_eq!(list[0].manifest.as_ref().unwrap().version, "1.0.0");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn broken_adapter_does_not_affect_other_adapters_and_rejects_escapes() {
        let root = make_temp("broken");
        let managed = root.join("managed");
        let good_src = root.join("good-src");
        write_adapter_pkg(&good_src, "good", "Good Adapter", "1.0.0", 1);
        install_adapter(&good_src, &managed, false).expect("install good");

        let broken_dir = managed.join("broken");
        fs::create_dir_all(&broken_dir).unwrap();
        fs::write(broken_dir.join(MANIFEST_FILENAME), "{not-json").unwrap();

        let bad_proto_src = root.join("bad-proto");
        write_adapter_pkg(&bad_proto_src, "old", "Old", "1.0.0", 99);
        assert!(matches!(
            inspect_install_source(&bad_proto_src, &managed),
            Err(AdapterInstallError::UnsupportedProtocol {
                found: 99,
                supported: 1
            })
        ));

        assert!(matches!(
            remove_adapter(&managed, "../outside"),
            Err(AdapterInstallError::UnsafePath(_))
        ));

        let list = discover_adapters(&managed);
        assert_eq!(list.len(), 2);
        assert!(list.iter().any(|a| a.id == "good" && a.is_ready()));
        assert!(
            list.iter()
                .any(|a| a.id == "broken" && matches!(a.status, AdapterStatus::InvalidManifest(_)))
        );

        let _ = fs::remove_dir_all(&root);
    }
}
