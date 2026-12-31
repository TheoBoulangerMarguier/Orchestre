use globset::{Glob, GlobSet, GlobSetBuilder};

use crate::paths::{Access, ToolError};

pub fn check_names(rel: &str, access: Access, extra: &[String]) -> Result<(), ToolError> {
    let parts: Vec<String> = rel
        .split(['/', '\\'])
        .filter(|p| !p.is_empty())
        .map(|p| p.to_string())
        .collect();
    for (i, part) in parts.iter().enumerate() {
        let lower = part.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            ".ssh" | ".aws" | ".azure" | ".gnupg" | ".kube" | ".docker"
        ) {
            return Err(ToolError::denied(
                "refused_secret",
                "that folder is refused",
            ));
        }
        if lower == ".git" {
            return Err(ToolError::denied("protected", ".git is refused"));
        }
        let is_last = i + 1 == parts.len();
        if is_last {
            check_file_name(&lower, part, access, extra)?;
        }
    }
    Ok(())
}

fn check_file_name(
    lower: &str,
    original: &str,
    access: Access,
    extra: &[String],
) -> Result<(), ToolError> {
    if access == Access::Search {
        return Ok(());
    }
    if matches!(access, Access::Write)
        && (lower == ".orchestre.toml" || lower == ".agents" || lower == ".codex")
    {
        return Err(ToolError::denied(
            "protected",
            "that file is write-protected",
        ));
    }
    if is_env(lower) {
        return Err(ToolError::denied(
            "refused_secret",
            "environment files are refused",
        ));
    }
    if is_key(lower) {
        return Err(ToolError::denied("refused_secret", "key files are refused"));
    }
    if is_credential(lower) {
        return Err(ToolError::denied(
            "refused_secret",
            "credential files are refused",
        ));
    }
    if is_lockfile(original) {
        return Err(ToolError::error("lockfile", "lockfiles are refused"));
    }
    if extra_match(original, extra) {
        return Err(ToolError::denied(
            "refused_secret",
            "that file matches a refused pattern",
        ));
    }
    Ok(())
}

fn is_env(lower: &str) -> bool {
    if matches!(lower, ".env.example" | ".env.sample" | ".env.template") {
        return false;
    }
    lower == ".env" || lower.starts_with(".env.") || lower.ends_with(".env")
}

fn is_key(lower: &str) -> bool {
    if lower.ends_with(".pub") {
        return false;
    }
    lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".pfx")
        || lower.ends_with(".p12")
        || lower.ends_with(".ppk")
        || lower.ends_with(".jks")
        || lower.ends_with(".keystore")
        || lower.ends_with(".kdbx")
        || lower.starts_with("id_rsa")
        || lower.starts_with("id_ed25519")
        || lower.starts_with("id_ecdsa")
        || lower.starts_with("id_dsa")
}

fn is_credential(lower: &str) -> bool {
    matches!(
        lower,
        ".netrc"
            | "_netrc"
            | ".npmrc"
            | ".pypirc"
            | ".git-credentials"
            | "credentials.toml"
            | "secrets.toml"
            | "secrets.json"
            | "secrets.yml"
            | "secrets.yaml"
    )
}

fn is_lockfile(name: &str) -> bool {
    matches!(
        name,
        "Cargo.lock"
            | "package-lock.json"
            | "npm-shrinkwrap.json"
            | "yarn.lock"
            | "pnpm-lock.yaml"
            | "poetry.lock"
            | "uv.lock"
            | "Pipfile.lock"
            | "composer.lock"
            | "Gemfile.lock"
            | "go.sum"
            | "packages.lock.json"
    )
}

fn extra_match(name: &str, extra: &[String]) -> bool {
    if extra.is_empty() {
        return false;
    }
    let mut builder = GlobSetBuilder::new();
    for pat in extra {
        if let Ok(glob) = Glob::new(pat) {
            builder.add(glob);
        }
    }
    builder
        .build()
        .map(|s: GlobSet| s.is_match(name))
        .unwrap_or(false)
}

pub fn is_binary(bytes: &[u8]) -> bool {
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return false;
    }
    bytes.iter().take(8192).any(|&b| b == 0)
}
