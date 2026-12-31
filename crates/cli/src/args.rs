//! 看懂使用者打的指令。
use std::{ffi::OsString, path::PathBuf};
use trc_net::upload::Destination;

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Version,
    List { json: bool },
    Open { host: String },
    Trust { host: String, fingerprint: Option<String> },
    Send { host: String, files: Vec<PathBuf>, to: Destination },
    Exec { host: String, command: String, timeout: u32, json: bool },
    Ls { host: String, path: String, json: bool },
    Get { host: String, from: String, to: Option<PathBuf>, force: bool },
    Put { host: String, from: PathBuf, to: String, force: bool },
}

pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, String> {
    let mut args = args.into_iter();
    let Some(verb) = args.next() else { return Ok(Command::Help) };
    let (mut plain, mut json, mut to, mut only_plain) = (Vec::new(), false, None, false);
    let (mut force, mut timeout) = (false, None);
    while let Some(arg) = args.next() {
        // 不是 Unicode 的只可能是檔名
        match arg.to_str() {
            Some(text) if !only_plain && text.starts_with('-') && text != "-" => match text {
                "--" => only_plain = true,
                "-h" | "--help" => return Ok(Command::Help),
                "--json" => json = true,
                "--force" => force = true,
                "--timeout" => {
                    let seconds = args.next().and_then(|v| v.to_str().and_then(|v| v.parse::<u32>().ok()));
                    timeout = Some(seconds.filter(|s| (1..=600).contains(s)).ok_or("--timeout 後面要接 1 到 600 秒")?);
                }
                _ => {
                    let value = match text.strip_prefix("--to") {
                        Some("") => args.next().and_then(|v| v.into_string().ok()).unwrap_or_default(),
                        Some(v) if v.starts_with('=') => v[1..].to_owned(),
                        _ => return Err(format!("沒有 {text} 這個選項。名稱開頭是減號時，前面先加 --")),
                    };
                    to = Some(Destination::parse(&value).ok_or("--to 後面要接 home、downloads、desktop 或 clipboard")?);
                }
            },
            _ => plain.push(arg),
        }
    }
    let verb = verb.to_string_lossy().into_owned();
    if (json && !["list", "exec", "ls"].contains(&verb.as_str()))
        || (to.is_some() && verb != "send")
        || (force && !["get", "put"].contains(&verb.as_str()))
        || (timeout.is_some() && verb != "exec")
    {
        return Err(format!("{verb} 不能用這個選項"));
    }
    let mut plain = plain.into_iter();
    let host = |plain: &mut dyn Iterator<Item = OsString>| -> Result<String, String> {
        let host = plain.next().ok_or("要指定主機，用 trc list 看有哪些")?;
        host.into_string().map_err(|_| "主機名稱不是有效的文字".to_owned())
    };
    let command = match verb.as_str() {
        "help" | "-h" | "--help" => return Ok(Command::Help),
        "version" | "-V" | "--version" => return Ok(Command::Version),
        "list" => Command::List { json },
        "open" => Command::Open { host: host(&mut plain)? },
        "trust" => {
            let host = host(&mut plain)?;
            let fingerprint = plain.next().map(|p| p.into_string().map_err(|_| "指紋不是有效的文字")).transpose()?;
            Command::Trust { host, fingerprint }
        }
        "send" => {
            let host = host(&mut plain)?;
            let files: Vec<PathBuf> = plain.by_ref().map(PathBuf::from).collect();
            if files.is_empty() {
                return Err("要指定至少一個檔案".into());
            }
            Command::Send { host, files, to: to.unwrap_or(Destination::Home) }
        }
        "exec" => {
            let host = host(&mut plain)?;
            let words: Option<Vec<String>> = plain.by_ref().map(|w| w.into_string().ok()).collect();
            let command = words.ok_or("指令不是有效的文字")?.join(" ");
            if command.is_empty() {
                return Err("要指定指令，例如 trc exec 主機 -- whoami".into());
            }
            Command::Exec { host, command, timeout: timeout.unwrap_or(60), json }
        }
        "ls" => {
            let host = host(&mut plain)?;
            let path = plain.next().map(|p| p.into_string().map_err(|_| "路徑不是有效的文字")).transpose()?;
            Command::Ls { host, path: path.unwrap_or_default(), json }
        }
        "get" => {
            let host = host(&mut plain)?;
            let from = plain.next().and_then(|p| p.into_string().ok()).ok_or("要指定遠端檔案")?;
            Command::Get { host, from, to: plain.next().map(PathBuf::from), force }
        }
        "put" => {
            let host = host(&mut plain)?;
            let from = plain.next().map(PathBuf::from).ok_or("要指定本機檔案")?;
            let to = plain.next().and_then(|p| p.into_string().ok()).ok_or("要指定遠端完整路徑")?;
            Command::Put { host, from, to, force }
        }
        _ => return Err(format!("沒有 {verb} 這個指令")),
    };
    match plain.next() {
        None => Ok(command),
        Some(extra) => Err(format!("多了 {}。名稱裡有空格時，要用雙引號包起來", extra.to_string_lossy())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Command, String> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn commands() {
        assert_eq!(p(&[]), Ok(Command::Help));
        assert_eq!(p(&["list", "--json"]), Ok(Command::List { json: true }));
        assert_eq!(p(&["open", "家裡 PC"]), Ok(Command::Open { host: "家裡 PC".into() }));
        assert_eq!(p(&["trust", "pc", "ab12"]), Ok(Command::Trust { host: "pc".into(), fingerprint: Some("ab12".into()) }));
        let send = |host: &str, files: &[&str], to| {
            Ok(Command::Send { host: host.into(), files: files.iter().map(PathBuf::from).collect(), to })
        };
        assert_eq!(p(&["send", "pc", "a", "b"]), send("pc", &["a", "b"], Destination::Home));
        assert_eq!(p(&["send", "--to", "downloads", "pc", "a"]), send("pc", &["a"], Destination::Downloads));
        assert_eq!(p(&["send", "--to", "desktop", "pc", "a"]), send("pc", &["a"], Destination::Desktop));
        assert_eq!(p(&["send", "pc", "a", "--to=clipboard"]), send("pc", &["a"], Destination::Clipboard));
        assert_eq!(p(&["send", "--", "--to", "-x"]), send("--to", &["-x"], Destination::Home));
    }

    #[test]
    fn remote_commands() {
        assert_eq!(
            p(&["exec", "pc", "--json", "--", "Get-ChildItem", "-Force"]),
            Ok(Command::Exec { host: "pc".into(), command: "Get-ChildItem -Force".into(), timeout: 60, json: true })
        );
        assert_eq!(p(&["ls", "pc"]), Ok(Command::Ls { host: "pc".into(), path: String::new(), json: false }));
        assert_eq!(
            p(&["get", "pc", r"C:\a.txt", "--force"]),
            Ok(Command::Get { host: "pc".into(), from: r"C:\a.txt".into(), to: None, force: true })
        );
    }

    #[test]
    fn mistakes() {
        for bad in [
            &["open"][..],
            &["open", "a", "b"],
            &["open", "--json", "a"],
            &["open", "--open=x"],
            &["send", "pc"],
            &["send", "pc", "a", "--to"],
            &["send", "pc", "a", "--to", "folder"],
            &["send", "pc", "a", "--password", "x"],
            &["list", "x"],
            &["exec", "pc"],
            &["exec", "pc", "-Force"],
            &["exec", "pc", "--timeout", "0", "--", "x"],
            &["ls", "pc", "a", "b"],
            &["put", "pc", "a"],
            &["ssh", "pc"],
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }
}
