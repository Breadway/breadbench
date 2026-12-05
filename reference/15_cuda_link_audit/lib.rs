#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuditError {
    MissingCudaLink,
    WrongCudaLinkOrder,
    MissingDynamicLibrary(String),
}
pub fn plan_link(libtorch_dir: &str, cuda: bool) -> Vec<String> {
    let mut plan = vec![format!("cargo:rustc-link-search=native={libtorch_dir}")];
    if cuda {
        plan.extend([
            "cargo:rustc-link-arg=-Wl,--no-as-needed".into(),
            "cargo:rustc-link-arg=-ltorch_cuda".into(),
            "cargo:rustc-link-arg=-Wl,--as-needed".into(),
        ]);
    }
    plan
}
pub fn audit_link(cuda: bool, directives: &[String], needed: &[String]) -> Result<(), AuditError> {
    if !cuda {
        return Ok(());
    }
    // The effective linker state, not the first occurrence of each flag: a
    // later --as-needed can turn an ordered link into an as-needed one.
    let mut no_as_needed = false;
    let (mut saw_no, mut saw_yes, mut saw_link) = (false, false, false);
    for d in directives {
        match d.as_str() {
            "cargo:rustc-link-arg=-Wl,--no-as-needed" => {
                no_as_needed = true;
                saw_no = true;
            }
            "cargo:rustc-link-arg=-Wl,--as-needed" => {
                no_as_needed = false;
                saw_yes = true;
            }
            "cargo:rustc-link-arg=-ltorch_cuda" => {
                if !no_as_needed {
                    return Err(AuditError::WrongCudaLinkOrder);
                }
                saw_link = true;
            }
            _ => {}
        }
    }
    if !saw_link || !saw_no || !saw_yes {
        return Err(AuditError::MissingCudaLink);
    }
    if no_as_needed {
        return Err(AuditError::WrongCudaLinkOrder);
    }
    for expected in [
        "libtorch_cuda.so",
        "libc10_cuda.so",
        "libcudart.so",
        "libcudnn.so",
    ] {
        // Versioned names (`libtorch_cuda.so.12`) are fine; a lookalike like
        // `libtorch_cuda.soevil` is not.
        let present = needed
            .iter()
            .any(|a| a == expected || a.starts_with(&format!("{expected}.")));
        if !present {
            return Err(AuditError::MissingDynamicLibrary(
                expected.trim_end_matches(".so").into(),
            ));
        }
    }
    Ok(())
}
