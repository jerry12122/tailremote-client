//! 主機清單與每台主機的設定（`hosts.json`）。密碼不在這裡，只記「有沒有存」。
use crate::tailscale::{Peer, DEFAULT_PORT};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use url::Url;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Manual {
    pub name: String,
    pub url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Prefs {
    /// 攔截系統快捷鍵
    pub capture: bool,
    /// 接受這台主機的自簽憑證
    pub allow_invalid_cert: bool,
    /// 系統鑰匙圈裡有這台的存取碼
    pub has_credential: bool,
    /// 上次把它拉成獨立視窗，下次就照樣開
    pub own_window: bool,
    /// 使用者自己取的名字；空的就用原本的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub alias: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { capture: true, allow_invalid_cert: false, has_credential: false, own_window: false, alias: String::new() }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HostsFile {
    pub version: u32,
    pub manual: Vec<Manual>,
    pub prefs: BTreeMap<String, Prefs>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    pub id: String,
    pub name: String,
    /// 沒改名時的名字：手動新增時填的，或 Tailscale 給的
    pub original_name: String,
    pub url: String,
    pub detail: String,
    pub manual: bool,
    /// Tailscale 回報的裝置連線狀態；手動主機沒有
    pub tailnet_online: Option<bool>,
    #[serde(flatten)]
    pub prefs: Prefs,
}

impl Host {
    fn named(mut self) -> Self {
        // hosts.json 可能被手改過，讀出來時也要清一次
        let alias = clean_name(&self.prefs.alias);
        if !alias.is_empty() {
            self.name = alias;
        }
        self
    }

    fn url_parsed(&self) -> Option<Url> {
        Url::parse(&self.url).ok()
    }
}

impl HostsFile {
    pub fn prefs(&self, id: &str) -> Prefs {
        self.prefs.get(id).cloned().unwrap_or_default()
    }

    pub fn set_prefs(&mut self, id: &str, prefs: Prefs) {
        if prefs == Prefs::default() {
            self.prefs.remove(id);
        } else {
            self.prefs.insert(id.to_string(), prefs);
        }
    }

    pub fn add(&mut self, name: &str, address: &str) -> Result<String, UrlError> {
        let url = normalize_url(address)?;
        let id = manual_id(&url);
        if self.manual.iter().any(|m| parsed_id(&m.url).as_deref() == Some(&id)) {
            return Err(UrlError::Duplicate);
        }
        let name = clean_name(name);
        let name = if name.is_empty() { url.host_str().unwrap_or_default().to_string() } else { name };
        self.version = 1;
        self.manual.push(Manual { name, url: url.into() });
        Ok(id)
    }

    /// 改名；空白或跟原本一樣就是回到原本的名字。
    pub fn rename(&mut self, host: &Host, name: &str) {
        let name = clean_name(name);
        let alias = if name == host.original_name { String::new() } else { name };
        let prefs = Prefs { alias, ..self.prefs(&host.id) };
        self.set_prefs(&host.id, prefs);
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.manual.len();
        self.manual.retain(|m| parsed_id(&m.url).as_deref() != Some(id));
        self.prefs.remove(id);
        self.manual.len() != before
    }

    /// 手動主機在前，接著是 tailnet 裝置。手改壞的網址直接略過。
    pub fn merge(&self, peers: &[Peer]) -> Vec<Host> {
        let manual = self.manual.iter().filter_map(|m| {
            let url = normalize_url(&m.url).ok()?;
            let id = manual_id(&url);
            Some(Host {
                prefs: self.prefs(&id),
                id,
                name: m.name.clone(),
                original_name: m.name.clone(),
                detail: url.origin().ascii_serialization(),
                url: url.into(),
                manual: true,
                tailnet_online: None,
            })
        });
        let auto = peers.iter().map(|p| {
            let id = format!("ts:{}", p.dns);
            Host {
                prefs: self.prefs(&id),
                id,
                name: p.name.clone(),
                original_name: p.name.clone(),
                url: p.url(),
                detail: [p.dns.as_str(), p.ip.as_str(), p.os.as_str()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · "),
                manual: false,
                tailnet_online: Some(p.online),
            }
        });
        manual.chain(auto).map(Host::named).collect()
    }
}

/// 名字會出現在標題、選單和終端機裡，拿掉控制字元和會把文字倒過來顯示的字元。
fn clean_name(name: &str) -> String {
    let hidden = |c: char| c.is_control() || matches!(c, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
    let name: String = name.trim().chars().filter(|c| !hidden(*c)).take(80).collect();
    name.trim().into()
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum UrlError {
    Empty,
    Invalid,
    Scheme,
    Credentials,
    Duplicate,
}

impl UrlError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Empty => "請輸入主機位址",
            Self::Invalid => "看不懂這個位址，範例：192.168.1.20:8080 或 https://pc.example.ts.net:7443",
            Self::Scheme => "只支援 http 和 https",
            Self::Credentials => "位址裡不要放帳號密碼，請改用「記住存取碼」",
            Self::Duplicate => "這台主機已經在清單裡",
        }
    }
}

/// 沒寫 scheme 時：沒寫埠或埠是 7443 當成 Tailscale 模式（https），
/// 其他埠當成 TailRemote 的區網直連模式（它只提供 http）。
pub fn normalize_url(input: &str) -> Result<Url, UrlError> {
    let input = input.trim();
    if input.is_empty() {
        return Err(UrlError::Empty);
    }
    let mut url = if input.contains("://") {
        Url::parse(input).map_err(|_| UrlError::Invalid)?
    } else {
        let guess = Url::parse(&format!("http://{input}")).map_err(|_| UrlError::Invalid)?;
        match guess.port() {
            // Url 會吃掉 http 的預設埠 80，分不出有沒有寫，所以回頭看原字串
            None if !input.split('/').next().unwrap_or_default().ends_with(":80") => {
                let mut u = Url::parse(&format!("https://{input}")).map_err(|_| UrlError::Invalid)?;
                u.set_port(Some(DEFAULT_PORT)).map_err(|_| UrlError::Invalid)?;
                u
            }
            Some(DEFAULT_PORT) => Url::parse(&format!("https://{input}")).map_err(|_| UrlError::Invalid)?,
            _ => guess,
        }
    };
    if !matches!(url.scheme(), "http" | "https") {
        return Err(UrlError::Scheme);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(UrlError::Credentials);
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(UrlError::Invalid);
    }
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

fn manual_id(url: &Url) -> String {
    format!("url:{}", url.origin().ascii_serialization())
}

fn parsed_id(url: &str) -> Option<String> {
    normalize_url(url).ok().map(|u| manual_id(&u))
}

/// 視窗代號只能用英數，所以取 FNV-1a 雜湊。
pub fn window_label(id: &str) -> String {
    let h = id.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    format!("session-{h:016x}")
}

/// 外面傳進來的視窗代號，只收 `window_label` 做得出來的樣子。
pub fn is_window_label(label: &str) -> bool {
    label.strip_prefix("session-").is_some_and(|h| h.len() == 16 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// 用名稱、DNS 名稱、IP 或網址找主機，要完全相同（不分大小寫）。
/// 找不到回傳空清單，不只一台就全部列出來，不替使用者猜。
pub fn lookup<'a>(hosts: &'a [Host], query: &str) -> Result<&'a Host, Vec<&'a Host>> {
    let query = query.trim().trim_end_matches('.').to_lowercase();
    if query.is_empty() {
        return Err(Vec::new());
    }
    let address = normalize_url(&query).ok();
    let search = |f: &dyn Fn(&Host) -> bool| unique(hosts.iter().filter(|h| f(h)));
    let mut found = search(&|h| matches(h, &query, address.as_ref()));
    if found.is_empty() {
        // 改過名的主機，用原本的名字也找得到；但現在就叫這個名字的優先
        found = search(&|h| h.original_name.trim().to_lowercase() == query);
    }
    match found[..] {
        [host] => Ok(host),
        _ => Err(found),
    }
}

fn unique<'a>(hosts: impl Iterator<Item = &'a Host>) -> Vec<&'a Host> {
    let mut found: Vec<&Host> = Vec::new();
    for host in hosts {
        // 同一個網址手動加過、Tailscale 也有，其實是同一台
        if !found.iter().any(|f| f.url_parsed().zip(host.url_parsed()).is_some_and(|(a, b)| same_origin(&a, &b))) {
            found.push(host);
        }
    }
    found
}

fn matches(host: &Host, query: &str, address: Option<&Url>) -> bool {
    if host.name.trim().to_lowercase() == query {
        return true;
    }
    let Some(url) = host.url_parsed() else { return false };
    if address.is_some_and(|a| same_origin(a, &url)) {
        return true;
    }
    let name = match url.host() {
        Some(url::Host::Domain(d)) => d,
        // IPv6 的中括號可寫可不寫
        Some(_) => return url.host_str().is_some_and(|h| h.trim_matches(['[', ']']) == query.trim_matches(['[', ']'])),
        None => return false,
    };
    name == query
        || name.split('.').next() == Some(query)
        || host.detail.split(" · ").any(|part| part == query && part.parse::<std::net::IpAddr>().is_ok())
}

pub fn same_origin(a: &Url, b: &Url) -> bool {
    a.origin().is_tuple() && a.origin() == b.origin()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn norm(s: &str) -> Result<String, UrlError> {
        normalize_url(s).map(String::from)
    }

    #[test]
    fn guesses_scheme_from_port() {
        assert_eq!(norm("pc.tail1.ts.net").unwrap(), "https://pc.tail1.ts.net:7443/");
        assert_eq!(norm(" pc:7443 ").unwrap(), "https://pc:7443/");
        assert_eq!(norm("192.168.1.20:8080").unwrap(), "http://192.168.1.20:8080/");
        assert_eq!(norm("192.168.1.20:80").unwrap(), "http://192.168.1.20/");
        assert_eq!(norm("https://x.test/app?t=1#z").unwrap(), "https://x.test/app");
        assert_eq!(norm("[fd7a::1]:9000").unwrap(), "http://[fd7a::1]:9000/");
    }

    #[test]
    fn rejects_dangerous_or_broken() {
        assert_eq!(norm(""), Err(UrlError::Empty));
        assert_eq!(norm("file:///c:/windows"), Err(UrlError::Scheme));
        assert_eq!(norm("https://me:pw@host"), Err(UrlError::Credentials));
        assert_eq!(norm("javascript:alert(1)"), Err(UrlError::Invalid));
        assert_eq!(norm("http://"), Err(UrlError::Invalid));
    }

    #[test]
    fn add_remove_merge() {
        let mut f = HostsFile::default();
        let id = f.add("", "192.168.1.20:8080").unwrap();
        assert_eq!(f.add("again", "http://192.168.1.20:8080/x"), Err(UrlError::Duplicate));
        f.set_prefs(&id, Prefs { capture: false, ..Default::default() });
        let peer = Peer { name: "Office".into(), dns: "o.t.ts.net".into(), ip: "100.1.1.1".into(), os: "windows".into(), online: true };
        let hosts = f.merge(&[peer]);
        assert_eq!(hosts.len(), 2);
        assert!(!hosts[0].prefs.capture && hosts[1].prefs.capture);
        assert_eq!(hosts[1].detail, "o.t.ts.net · 100.1.1.1 · windows");
        // 存檔再讀回來要一樣，而且檔案裡沒有任何密碼欄位
        let json = serde_json::to_string(&f).unwrap();
        assert!(!json.contains("password"));
        let back: HostsFile = serde_json::from_str(&json).unwrap();
        assert_eq!(back.manual, f.manual);
        assert_eq!(back.prefs, f.prefs);
        assert!(f.remove(&id) && f.manual.is_empty() && f.prefs.is_empty());
    }

    #[test]
    fn old_or_partial_files_still_load() {
        let f: HostsFile = serde_json::from_str(r#"{"prefs":{"ts:a":{"allowInvalidCert":true}}}"#).unwrap();
        assert!(f.prefs("ts:a").capture && f.prefs("ts:a").allow_invalid_cert);
    }

    #[test]
    fn renaming_survives_reload_and_can_be_undone() {
        let mut f = HostsFile::default();
        f.add("家裡", "192.168.1.20:8080").unwrap();
        let peers = |name: &str| {
            [("nas", "nas.t.ts.net"), (name, "office.t.ts.net")]
                .map(|(n, dns)| Peer { name: n.into(), dns: dns.into(), ip: String::new(), os: "linux".into(), online: true })
        };
        let named = |f: &HostsFile, peer: &str| f.merge(&peers(peer)).into_iter().map(|h| h.name).collect::<Vec<_>>();
        let before = f.merge(&peers("office"));
        f.rename(&before[0], " 客廳 ");
        f.rename(&before[2], "公司\u{202e}\n的電腦");
        assert_eq!(named(&f, "office"), ["客廳", "nas", "公司的電腦"]);
        // 重開程式、重新掃描、Tailscale 那邊改名都不影響
        let json = serde_json::to_string(&f).unwrap();
        let mut f: HostsFile = serde_json::from_str(&json).unwrap();
        assert_eq!(named(&f, "office-2"), ["客廳", "nas", "公司的電腦"]);
        // 改別的設定不會弄丟名字
        let id = before[2].id.clone();
        f.set_prefs(&id, Prefs { capture: false, ..f.prefs(&id) });
        let hosts = f.merge(&peers("office"));
        let find = |q: &str| lookup(&hosts, q).map(|h| h.id.as_str()).map_err(|v| v.len());
        assert_eq!(find("公司的電腦"), Ok("ts:office.t.ts.net"));
        assert_eq!(find("office"), Ok("ts:office.t.ts.net"));
        assert_eq!(find("家裡"), Ok("url:http://192.168.1.20:8080"));
        // 把另一台改成別台原本的名字：以現在的名字為準
        f.rename(&hosts[0], "Backup");
        f.rename(&hosts[2], "家裡");
        assert_eq!(lookup(&f.merge(&peers("office")), "家裡").unwrap().id, "ts:office.t.ts.net");
        // 清空就回到原本的名字
        f.rename(&hosts[0], "  ");
        f.rename(&hosts[2], "office");
        assert_eq!(named(&f, "office"), ["家裡", "nas", "office"]);
        assert!(!serde_json::to_string(&f).unwrap().contains("alias"));
    }

    #[test]
    fn hand_edited_alias_is_cleaned() {
        let f: HostsFile = serde_json::from_str(r#"{"prefs":{"ts:a":{"alias":"\u001b[31m壞\u202e名"},"ts:b":{"alias":"\u202e"}}}"#).unwrap();
        let peers = ["a", "b"].map(|n| Peer { name: n.into(), dns: n.into(), ip: String::new(), os: String::new(), online: true });
        let names: Vec<String> = f.merge(&peers).into_iter().map(|h| h.name).collect();
        assert_eq!(names, ["[31m壞名", "b"]);
    }

    #[test]
    fn labels_are_stable_and_safe() {
        let l = window_label("url:http://192.168.1.20:8080");
        assert_eq!(l, window_label("url:http://192.168.1.20:8080"));
        assert_ne!(l, window_label("url:http://192.168.1.21:8080"));
        assert!(l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    }

    #[test]
    fn finds_hosts_without_guessing() {
        let mut f = HostsFile::default();
        f.add("家裡", "192.168.1.20:8080").unwrap();
        f.add("office", "https://nas.t.ts.net:7443").unwrap();
        f.add("--to", "http://10.0.0.9:9000").unwrap();
        let peer = |name: &str, dns: &str, ip: &str| Peer {
            name: name.into(), dns: dns.into(), ip: ip.into(), os: "windows".into(), online: true,
        };
        let hosts = f.merge(&[
            peer("Office", "office.t.ts.net", "100.1.1.1"),
            peer("NAS", "nas.t.ts.net", "100.1.1.2"),
        ]);
        let find = |q: &str| lookup(&hosts, q).map(|h| h.url.as_str()).map_err(|v| v.len());
        assert_eq!(find("家裡"), Ok("http://192.168.1.20:8080/"));
        assert_eq!(find("192.168.1.20"), Ok("http://192.168.1.20:8080/"));
        assert_eq!(find("192.168.1.20:8080"), Ok("http://192.168.1.20:8080/"));
        assert_eq!(find("100.1.1.1"), Ok("https://office.t.ts.net:7443/"));
        assert_eq!(find("OFFICE.t.ts.net."), Ok("https://office.t.ts.net:7443/"));
        assert_eq!(find("--to"), Ok("http://10.0.0.9:9000/"));
        // 手動的 office 和 Tailscale 的 Office 是兩台，要請使用者選
        assert_eq!(find("office"), Err(2));
        // 同一個網址只算一台，用手動的那筆
        assert_eq!(find("nas"), Ok("https://nas.t.ts.net:7443/"));
        assert_eq!(lookup(&hosts, "nas").unwrap().name, "office");
        for q in ["", " ", "off", "windows", "o ffice", "office;calc", "*"] {
            assert_eq!(find(q), Err(0), "{q}");
        }
    }

    #[test]
    fn only_our_own_labels() {
        assert!(is_window_label(&window_label("ts:任何東西 \"&|")));
        for bad in ["hub", "session-", "session-xyz", "session-0123456789abcdeF", "session-0123456789abcdef0", "../session-0123456789abcdef"] {
            assert!(!is_window_label(bad), "{bad}");
        }
    }

    #[test]
    fn origin_check() {
        let u = |s| Url::parse(s).unwrap();
        assert!(same_origin(&u("https://a:7443/x"), &u("https://a:7443/")));
        assert!(!same_origin(&u("https://a:7443/"), &u("https://a:7444/")));
        assert!(!same_origin(&u("http://a/"), &u("https://a/")));
        assert!(!same_origin(&u("data:text/html,x"), &u("data:text/html,x")));
    }
}
