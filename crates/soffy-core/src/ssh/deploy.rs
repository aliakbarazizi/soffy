use std::sync::Arc;

use super::connect::{Prompter, connect};
use crate::error::{AppError, Result, not_found};
use crate::vault::VaultStore;

fn only(text: &str, allowed: impl Fn(char) -> bool) -> bool {
    !text.is_empty() && text.chars().all(allowed)
}

/// The line for authorized_keys, reduced to characters that are safe in single quotes.
pub fn authorized_keys_line(public_key: &str) -> Result<String> {
    let mut parts = public_key.split_whitespace();
    let (kind, blob) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let kind_ok = only(kind, |c| {
        c.is_ascii_lowercase() || c.is_ascii_digit() || "@.-".contains(c)
    });
    let blob_ok = only(blob, |c| c.is_ascii_alphanumeric() || "+/=".contains(c));
    if !kind_ok || !blob_ok {
        return Err(AppError::new(
            "INVALID",
            "This public key is not in a form that can be installed.",
        ));
    }
    let comment: String = parts
        .collect::<Vec<_>>()
        .join("-")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "@._-".contains(*c))
        .collect();
    Ok(if comment.is_empty() {
        format!("{kind} {blob}")
    } else {
        format!("{kind} {blob} {comment}")
    })
}

/// Adds a public key to the account's authorized_keys on a host (like ssh-copy-id).
pub async fn deploy_key(
    store: &Arc<VaultStore>,
    prompter: &Arc<dyn Prompter>,
    key_id: &str,
    host_id: &str,
) -> Result<()> {
    let public_key = store
        .read(|data| {
            data.keys
                .iter()
                .find(|k| k.id == key_id)
                .map(|k| k.public_key.clone())
        })?
        .ok_or_else(|| not_found("Key"))?;
    let line = authorized_keys_line(&public_key)?;

    let script = [
        "umask 077".to_owned(),
        "mkdir -p ~/.ssh".to_owned(),
        "touch ~/.ssh/authorized_keys".to_owned(),
        format!(
            "grep -qxF '{line}' ~/.ssh/authorized_keys || echo '{line}' >> ~/.ssh/authorized_keys"
        ),
    ]
    .join(" && ");

    let connection = connect(store, host_id, prompter, None).await?;
    let (output, status) = connection.exec(&script, 4_096).await?;
    if status == Some(0) {
        return Ok(());
    }
    let label = &connection.host.label;
    let detail = output.trim();
    Err(AppError::new(
        "DEPLOY",
        if detail.is_empty() {
            format!("{label} could not save the key.")
        } else {
            format!("{label} could not save the key: {detail}")
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::authorized_keys_line;

    #[test]
    fn will_not_build_a_shell_command_from_a_malformed_public_key() {
        assert!(authorized_keys_line("ssh-ed25519 AAAA'; rm -rf ~; '").is_err());
        assert!(authorized_keys_line("").is_err());
        assert!(authorized_keys_line("ssh-ed25519").is_err());
        assert_eq!(
            authorized_keys_line("ssh-ed25519 AAAAC3Nz my laptop; $(x)").unwrap(),
            "ssh-ed25519 AAAAC3Nz my-laptop-x"
        );
        assert_eq!(
            authorized_keys_line(" ssh-rsa AAAA+/= ").unwrap(),
            "ssh-rsa AAAA+/="
        );
    }
}
