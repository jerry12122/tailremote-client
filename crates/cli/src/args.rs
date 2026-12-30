//! 看懂使用者打的指令。
use std::{ffi::OsString, path::PathBuf};
use trc_net::upload::Destination;

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Version,
    List { json: bool },
    Open { host: String },
    Send { host: String, files: Vec<PathBuf>, to: Destination },
}

pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, String> {
    let mut args = args.into_iter();
    let Some(verb) = args.next() else { return Ok(Command::Help) };
    let (mut plain, mut json, mut to, mut only_plain) = (Vec::new(), false, None, false);
    while let Some(arg) = args.next() {
        // 不是 Unicode 的只可能是檔名
        match arg.to_str() {
            Some(text) if !only_plain && text.starts_with('-') && text != "-" => match text {
                "--" => only_plain = true,
                "-h" | "--help" => return Ok(Command::Help),
                "--json" => json = true,
                _ => {
                    let value = match text.strip_prefix("--to") {
                        Some("") => args.next().and_then(|v| v.into_string().ok()).unwrap_or_default(),
                        Some(v) if v.starts_with('=') => v[1..].to_owned(),
                        _ => return Err(format!("沒有 {text} 這個選項。名稱開頭是減號時，前面先加 --")),
                    };
                    to = Some(Destination::parse(&value).ok_or("--to 後面要接 downloads、desktop 或 clipboard")?);
                }
            },
            _ => plain.push(arg),
        }
    }
    let verb = verb.to_string_lossy().into_owned();
    if (json && verb != "list") || (to.is_some() && verb != "send") {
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
        "send" => {
            let host = host(&mut plain)?;
            let files: Vec<PathBuf> = plain.by_ref().map(PathBuf::from).collect();
            if files.is_empty() {
                return Err("要指定至少一個檔案".into());
            }
            Command::Send { host, files, to: to.unwrap_or(Destination::Downloads) }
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
        let send = |host: &str, files: &[&str], to| {
            Ok(Command::Send { host: host.into(), files: files.iter().map(PathBuf::from).collect(), to })
        };
        assert_eq!(p(&["send", "pc", "a", "b"]), send("pc", &["a", "b"], Destination::Downloads));
        assert_eq!(p(&["send", "--to", "desktop", "pc", "a"]), send("pc", &["a"], Destination::Desktop));
        assert_eq!(p(&["send", "pc", "a", "--to=clipboard"]), send("pc", &["a"], Destination::Clipboard));
        assert_eq!(p(&["send", "--", "--to", "-x"]), send("--to", &["-x"], Destination::Downloads));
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
            &["ssh", "pc"],
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }
}
