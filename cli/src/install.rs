// Where complier's parts live. An installed release is one folder: bin/complier, lib/complier-cel.jar
// (the CEL backend), lib/ProB (ProB, which install.sh downloads), plugin/, packages/ and examples/.
// A complier built from a checkout instead finds the CEL backend cel/build.sh wrote and the ProB
// prob/fetch.sh downloaded. COMPLIER_CEL (a backend.json) and COMPLIER_PROB (probcli) override both.

use std::path::PathBuf;

// The release folder this binary runs from, if it runs from one.
pub fn root() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let root = exe.parent()?.parent()?.to_path_buf();
    root.join("lib/complier-cel.jar").is_file().then_some(root)
}
