use std::ffi::OsString;
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};

/// Absolute path in `\\?\` form, so paths longer than 260 characters work.
pub fn verbatim(path: &Path) -> io::Result<PathBuf> {
    let abs = std::path::absolute(path)?;
    let Some(Component::Prefix(prefix)) = abs.components().next() else {
        return Ok(abs);
    };
    let mut out = OsString::new();
    match prefix.kind() {
        Prefix::Disk(_) => {
            out.push(r"\\?\");
            out.push(&abs);
        }
        Prefix::UNC(server, share) => {
            out.push(r"\\?\UNC\");
            out.push(server);
            out.push(r"\");
            out.push(share);
            // `components` yields the prefix, then the root, then the rest.
            let rest: PathBuf = abs.components().skip(2).collect();
            out.push(r"\");
            out.push(rest);
        }
        _ => return Ok(abs),
    }
    Ok(PathBuf::from(out))
}

/// The path without its `\\?\` prefix, for showing to people.
pub fn display(path: &Path) -> String {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        s.into_owned()
    }
}

/// Resolves links in the part of `path` that exists and keeps the rest as is.
pub fn resolve(path: &Path) -> io::Result<PathBuf> {
    let mut tail = Vec::new();
    let mut current = path;
    loop {
        match current.canonicalize() {
            Ok(mut base) => {
                base.extend(tail.iter().rev());
                return Ok(base);
            }
            Err(e) => match (current.parent(), current.file_name()) {
                (Some(parent), Some(name)) if e.kind() == io::ErrorKind::NotFound => {
                    tail.push(name);
                    current = parent;
                }
                _ => return Err(e),
            },
        }
    }
}

/// Comparison key: Windows file names are case-insensitive.
pub fn key(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbatim_round_trips() {
        for p in [r"C:\a\b", r"C:\", r"\\srv\share\a\b"] {
            let v = verbatim(Path::new(p)).unwrap();
            assert!(v.to_string_lossy().starts_with(r"\\?\"));
            assert_eq!(display(&v), p);
            assert_eq!(verbatim(&v).unwrap(), v);
        }
    }
}
