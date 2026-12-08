//! The messages that `archive.rs` and `manifest.rs` need. Same interface as in Trophy
//! Loader, so that both files are the same in the two projects.

pub struct Texts {
    pub err_open: &'static str,
    pub err_not_zip: &'static str,
    pub err_mod: &'static str,
    pub err_no_manifest: &'static str,
    pub err_format: &'static str,
    pub err_value: &'static str,
    pub err_path: &'static str,
    pub err_duplicate: &'static str,
    pub err_dll: &'static str,
    pub err_image: &'static str,
    pub err_too_big: &'static str,
}

static EN: Texts = Texts {
    err_open: "can't be opened: {err}",
    err_not_zip: "not a readable zip",
    err_mod: "{err}",
    err_no_manifest: "not a TT3 mod (it needs a single mod.toml, at the root or in a folder)",
    err_format: "format {format} is not supported yet",
    err_value: "\"{key}\" is missing or invalid",
    err_path: "forbidden location: {path}",
    err_duplicate: "duplicate file: {path}",
    err_dll: "DLL missing, or not declared in mod.toml: {path}",
    err_image: "image refused (format, proportions or size): {path}",
    err_too_big: "file too big: {path}",
};

pub fn tx() -> &'static Texts {
    &EN
}

pub fn fill(text: &str, values: &[(&str, &str)]) -> String {
    let mut out = text.to_owned();
    for (key, value) in values {
        out = out.replace(&format!("{{{key}}}"), value);
    }
    out
}
