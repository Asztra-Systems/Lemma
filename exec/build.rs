fn main() {
    // Without this a release build of the SDK reports every execution to Microsoft. Cargo's own configuration says it too, but
    // only if somebody builds from the right directory.
    println!("cargo:rerun-if-env-changed=MXC_TELEMETRY_COMPONENT_PATH");
    if std::env::var_os("CARGO_FEATURE_MXC").is_some() {
        let path = std::env::var_os("MXC_TELEMETRY_COMPONENT_PATH");
        assert!(path.is_some_and(|path| path.is_empty()), "MXC_TELEMETRY_COMPONENT_PATH has to be set and empty");
    }
    // Most libraries beside the helper are not taken for those of Windows, not all. Lemma starts it so that none is.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
}
