use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use super::connect::Connection;

const TIMEOUT: Duration = Duration::from_secs(6);
const MAX_OUTPUT: usize = 8_192;

/// One read-only command; every part may fail on a system that lacks it.
const PROBE: &str = "cat /etc/os-release 2>/dev/null; uname -s 2>/dev/null";

static ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^ID=["']?([A-Za-z0-9._-]{1,32})["']?\s*$"#).expect("a valid pattern")
});
static ROUTEROS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new("(?i)routeros|mikrotik|bad command name").expect("a valid pattern")
});
static WINDOWS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new("(?i)is not recognized as an internal or external command|microsoft windows")
        .expect("a valid pattern")
});

/// Names the system from what the probe printed: the `ID` of /etc/os-release
/// where there is one (`ubuntu`, `debian`, ...), otherwise the kernel name, and
/// for machines without a POSIX shell whatever their complaint gives away.
pub fn parse_os(output: &str) -> String {
    if let Some(id) = ID.captures(output) {
        return id[1].to_lowercase();
    }
    for line in output.lines() {
        let kernel = match line.trim().to_lowercase().as_str() {
            "linux" => "linux",
            "darwin" => "macos",
            "freebsd" => "freebsd",
            "openbsd" => "openbsd",
            "netbsd" => "netbsd",
            _ => continue,
        };
        return kernel.into();
    }
    if ROUTEROS.is_match(output) {
        return "routeros".into();
    }
    if WINDOWS.is_match(output) {
        return "windows".into();
    }
    "unknown".into()
}

/// Asks a connected server what it runs. None when this attempt could not
/// tell (the connection went away, the server never answered), so that the
/// next connect tries again; `unknown` means the server answered and would not
/// say, which is not worth asking twice.
pub async fn detect_os(connection: &Connection) -> Option<String> {
    match tokio::time::timeout(TIMEOUT, connection.exec(PROBE, MAX_OUTPUT)).await {
        Err(_) => None,
        Ok(Ok((output, _))) => Some(parse_os(&output)),
        Ok(Err(_)) if connection.is_closed() => None,
        // The server refuses commands next to the shell (a bastion, a forced
        // command): it will refuse next time too.
        Ok(Err(_)) => Some("unknown".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::parse_os;

    #[test]
    fn reads_the_id_of_os_release() {
        let ubuntu =
            "PRETTY_NAME=\"Ubuntu 24.04 LTS\"\nNAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\nLinux\n";
        assert_eq!(parse_os(ubuntu), "ubuntu");
        assert_eq!(
            parse_os("NAME=\"Rocky Linux\"\nID=\"rocky\"\nVERSION_ID=\"9.4\"\nLinux\n"),
            "rocky"
        );
        assert_eq!(parse_os("ID='opensuse-leap'\nLinux\n"), "opensuse-leap");
        assert_eq!(parse_os("NAME=x\r\nID=Debian\r\nLinux\r\n"), "debian");
    }

    #[test]
    fn is_not_fooled_by_keys_that_only_end_in_id() {
        assert_eq!(
            parse_os("VERSION_ID=\"12\"\nBUILD_ID=rolling\nID=debian\nLinux\n"),
            "debian"
        );
        assert_eq!(parse_os("VERSION_ID=\"12\"\nLinux\n"), "linux");
    }

    #[test]
    fn falls_back_to_the_kernel_name() {
        assert_eq!(parse_os("Linux\n"), "linux");
        assert_eq!(parse_os("Darwin\n"), "macos");
        assert_eq!(parse_os("FreeBSD\r\n"), "freebsd");
    }

    #[test]
    fn recognizes_machines_without_a_posix_shell_by_their_complaint() {
        assert_eq!(
            parse_os("bad command name cat (line 1 column 1)\n"),
            "routeros"
        );
        assert_eq!(
            parse_os(
                "'cat' is not recognized as an internal or external command,\r\noperable program"
            ),
            "windows"
        );
    }

    #[test]
    fn says_unknown_when_nothing_gives_it_away() {
        assert_eq!(parse_os(""), "unknown");
        assert_eq!(parse_os("This account is restricted.\n"), "unknown");
    }
}
