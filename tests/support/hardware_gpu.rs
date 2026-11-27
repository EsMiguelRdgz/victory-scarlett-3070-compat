//! Shared by Windows graphics test binaries. The named kernel object exists
//! for the lifetime of its handle, including across Windows sessions.

use std::os::windows::io::{FromRawHandle, OwnedHandle};

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, SetLastError};
use windows::Win32::System::Threading::CreateEventW;
use windows::core::PCWSTR;

pub(crate) fn authorized() -> bool {
    std::env::var_os("VICTORY_TEST_HARDWARE_GPU").is_some_and(|v| v == "1")
}

pub(crate) fn acquire() -> Result<OwnedHandle, String> {
    if !authorized() {
        return Err("physical GPU requires VICTORY_TEST_HARDWARE_GPU=1".into());
    }
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if !args.iter().any(|arg| arg == "--exact") || !args.iter().any(|arg| arg == "--test-threads=1")
    {
        return Err("physical GPU requires one exact test with --test-threads=1".into());
    }

    lease(r"Global\VictoryScarlett.PhysicalGpuTests")
}

fn lease(name: &str) -> Result<OwnedHandle, String> {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: the name is NUL terminated and the handle is transferred once.
    // Capture last error before another Win32 call can overwrite it.
    unsafe {
        SetLastError(ERROR_SUCCESS);
        let handle = CreateEventW(None, false, false, PCWSTR(name.as_ptr()))
            .map_err(|e| format!("physical GPU workload lock: {e}"))?;
        let already_exists = GetLastError() == ERROR_ALREADY_EXISTS;
        let lease = OwnedHandle::from_raw_handle(handle.0);
        if already_exists {
            return Err("physical GPU workload lock is already held".into());
        }
        Ok(lease)
    }
}

#[test]
fn the_machine_wide_lease_is_exclusive_and_reusable() {
    const CHILD_LOCK: &str = "VICTORY_SYNTHETIC_LOCK_CHILD";
    if let Ok(name) = std::env::var(CHILD_LOCK) {
        assert_eq!(
            lease(&name).unwrap_err(),
            "physical GPU workload lock is already held"
        );
        return;
    }

    let name = format!(
        r"Global\VictoryScarlett.PhysicalGpuTests.Synthetic.{}",
        std::process::id()
    );
    let first = lease(&name).expect("create the synthetic lock");
    assert_eq!(
        lease(&name).unwrap_err(),
        "physical GPU workload lock is already held"
    );
    let (_, module) = module_path!().split_once("::").unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .arg(format!(
            "{module}::the_machine_wide_lease_is_exclusive_and_reusable"
        ))
        .args(["--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_LOCK, &name)
        .output()
        .expect("start the synthetic lock contender");
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed;"),
        "child output: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    drop(first);
    let _next = lease(&name).expect("a dropped lock can be reacquired");
}
