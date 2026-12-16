//! Runtime files belong to the user, never the machine that compiled the binary.
use std::path::PathBuf;

pub fn data_dir() -> PathBuf {
    // The UI/export tests must never load or overwrite a real user's state.
    if cfg!(test) {
        return std::env::temp_dir().join(format!("dynamics-lab-tests-{}", std::process::id()));
    }
    if let Some(path) = std::env::var_os("DYNAMICS_LAB_DATA_DIR") {
        let path = PathBuf::from(path);
        if path.is_absolute() { return path; }
    }
    #[cfg(target_os = "windows")]
    if let Some(path) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(path).join("DynamicsLab");
    }
    #[cfg(target_os = "macos")]
    if let Some(path) = std::env::var_os("HOME") {
        return PathBuf::from(path).join("Library/Application Support/DynamicsLab");
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(path) = std::env::var_os("XDG_DATA_HOME") {
            let path = PathBuf::from(path);
            if path.is_absolute() { return path.join("dynamics-lab"); }
        }
        if let Some(path) = std::env::var_os("HOME") {
            return PathBuf::from(path).join(".local/share/dynamics-lab");
        }
    }
    std::env::temp_dir().join("DynamicsLab")
}

pub fn cache_dir() -> PathBuf { data_dir().join("cache") }
