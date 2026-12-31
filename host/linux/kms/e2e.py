"""端到端測試（由 e2e.sh 在特權容器裡執行）。
headless Chromium → tailremoted :7444 → 本機 tailremote :7442 → WebRTC → uinput。"""
import base64, fcntl, glob, json, os, select, signal, socket, ssl, stat, struct, subprocess, sys, time
import urllib.error, urllib.request
import websocket

PASSWORD = "e2e-password"
OUT, BUILD, RUN = "/out", "/build", "/tmp/e2e"
failures = []


def check(name, ok, detail=""):
    print(f"{'PASS' if ok else 'FAIL'}  {name}  {detail}", flush=True)
    if not ok:
        failures.append(name)


def wait(what, seconds=20):
    end = time.time() + seconds
    while time.time() < end:
        try:
            value = what()
            if value:
                return value
        except OSError:
            pass
        time.sleep(0.2)
    return None


def spawn(name, argv, **env):
    log = open(f"{OUT}/{name}.log", "w")
    return subprocess.Popen(argv, env={**os.environ, **env}, stdout=log, stderr=log)


class Page:
    def __init__(self, url):
        self.ws = websocket.create_connection(url, timeout=30)
        self.seq = 0
        self.console = []

    def call(self, method, **params):
        self.seq += 1
        self.ws.send(json.dumps({"id": self.seq, "method": method, "params": params}))
        while True:
            message = json.loads(self.ws.recv())
            if message.get("method") in ("Runtime.consoleAPICalled", "Runtime.exceptionThrown",
                                         "Network.responseReceived", "Network.loadingFailed", "Log.entryAdded"):
                p = message["params"]
                if "response" in p:
                    p = [p["response"]["status"], p["response"]["url"]]
                self.console.append(json.dumps(p)[:600])
            if message.get("id") == self.seq:
                if "error" in message:
                    raise RuntimeError(f"{method}: {message['error']}")
                return message["result"]

    def js(self, expression):
        result = self.call("Runtime.evaluate", expression=expression, awaitPromise=True, returnByValue=True)
        return result["result"].get("value")

    def screenshot(self, name):
        with open(f"{OUT}/{name}", "wb") as f:
            f.write(base64.b64decode(self.call("Page.captureScreenshot")["data"]))


def uinput_devices():
    """容器裡沒有 udev，自己建節點；EVIOCGRAB 讓事件只進到這裡，不會落到 Docker VM。"""
    found = {}
    os.makedirs("/dev/input", exist_ok=True)
    for sys_path in glob.glob("/sys/class/input/event*"):
        name = open(f"{sys_path}/device/name").read().strip()
        if not name.startswith("TailRemote"):
            continue
        node = f"/dev/input/{os.path.basename(sys_path)}"
        if not os.path.exists(node):
            major, minor = map(int, open(f"{sys_path}/dev").read().split(":"))
            os.mknod(node, stat.S_IFCHR | 0o600, os.makedev(major, minor))
        fd = os.open(node, os.O_RDONLY | os.O_NONBLOCK)
        fcntl.ioctl(fd, 0x40044590, 1)  # EVIOCGRAB
        found[name] = fd
    return found


def events(fd, seconds=1.0):
    out, end = [], time.time() + seconds
    while time.time() < end:
        if select.select([fd], [], [], 0.1)[0]:
            for _, _, kind, code, value in struct.iter_unpack("llHHi", os.read(fd, 24 * 64)):
                if kind:  # 略過 SYN
                    out.append((kind, code, value))
    return out


EV_KEY, EV_REL, EV_ABS = 1, 2, 3


def test_input(page, devices):
    pointer, keyboard = devices["TailRemote pointer"], devices["TailRemote keyboard"]
    box = page.js("JSON.stringify(document.getElementById('screen').getBoundingClientRect())")
    box = json.loads(box)
    # 16:9 影像以 contain 方式放在 video 元素裡
    scale = min(box["width"] / 1280, box["height"] / 720)
    left = box["x"] + (box["width"] - 1280 * scale) / 2
    top = box["y"] + (box["height"] - 720 * scale) / 2
    x, y = left + 1280 * scale * 0.25, top + 720 * scale * 0.75

    def mouse(kind, **extra):
        page.call("Input.dispatchMouseEvent", type=kind, x=x, y=y, **extra)

    mouse("mouseMoved")
    got = events(pointer)
    abs_x = [v for k, c, v in got if k == EV_ABS and c == 0]
    abs_y = [v for k, c, v in got if k == EV_ABS and c == 1]
    check("滑鼠移動", bool(abs_x and abs_y) and abs(abs_x[-1] - 16384) < 1000 and abs(abs_y[-1] - 49151) < 1000,
          f"ABS_X={abs_x[-1:]} ABS_Y={abs_y[-1:]}（預期約 16384/49151）")

    for button, code in (("left", 0x110), ("right", 0x111), ("middle", 0x112)):
        mouse("mousePressed", button=button, clickCount=1)
        mouse("mouseReleased", button=button, clickCount=1)
        got = [e for e in events(pointer) if e[0] == EV_KEY]
        check(f"滑鼠 {button} 鍵", got == [(EV_KEY, code, 1), (EV_KEY, code, 0)], str(got))

    mouse("mouseWheel", deltaX=0, deltaY=100)
    got = [e for e in events(pointer) if e[0] == EV_REL]
    check("滾輪往下", any(c == 8 and v < 0 for _, c, v in got) and any(c == 11 and v < 0 for _, c, v in got), str(got))
    mouse("mouseWheel", deltaX=100, deltaY=0)
    got = [e for e in events(pointer) if e[0] == EV_REL]
    check("水平滾輪往右", any(c == 6 and v > 0 for _, c, v in got) and any(c == 12 and v > 0 for _, c, v in got), str(got))

    for code, key, vk, evdev, mods in (("KeyA", "a", 65, 30, 0), ("Enter", "Enter", 13, 28, 0), ("KeyC", "c", 67, 46, 2)):
        for kind in ("rawKeyDown", "keyUp"):
            page.call("Input.dispatchKeyEvent", type=kind, code=code, key=key, windowsVirtualKeyCode=vk, modifiers=mods)
        got = [e[1:] for e in events(keyboard) if e[0] == EV_KEY]
        expect = [(evdev, 1), (evdev, 0)]
        if mods:  # 只帶旗標的 Ctrl 要由主機補上按下/放開
            expect = [(29, 1)] + expect + [(29, 0)]
        check(f"鍵盤 {'Ctrl+' if mods else ''}{code}", got == expect, str(got))


def frames_advance(page):
    frames = "document.getElementById('screen')?.getVideoPlaybackQuality().totalVideoFrames || 0"
    first = page.js(frames)
    return wait(lambda: page.js(frames) > first + 5, 30)


OFFERS = """(async () => {
  const id = (await (await fetch('/api/status')).json()).displays[0].id;
  const made = [];
  for (let i = 0; i < 8; i++) {
    const pc = new RTCPeerConnection();
    pc.addTransceiver('video', {direction: 'recvonly'});
    pc.createDataChannel('input');
    const offer = await pc.createOffer();
    const r = await fetch('/api/offer', {method: 'POST', headers: {'Content-Type': 'application/json'},
      body: JSON.stringify({sdp: offer.sdp, displayID: id, fps: 30, clientId: 'e2e-extra-000' + i})});
    const body = await r.json();
    made.push([r.status, body.code || '', body.sessionID || '']);
    pc.close();
  }
  return JSON.stringify(made);
})()"""


def key(page, kind, code, name, vk):
    page.call("Input.dispatchKeyEvent", type=kind, code=code, key=name, windowsVirtualKeyCode=vk)


def test_viewers(page, devices):
    """兩台裝置同時操作：互不踢掉、單邊斷線只放開自己的鍵、滿額拒絕新的。"""
    keyboard = devices["TailRemote keyboard"]
    browser = Page(json.load(urllib.request.urlopen("http://127.0.0.1:9222/json/version"))["webSocketDebuggerUrl"])
    context = browser.call("Target.createBrowserContext")["browserContextId"]
    target = browser.call("Target.createTarget", url="https://127.0.0.1:7444/", browserContextId=context,
                          newWindow=True)["targetId"]
    other = Page(f"ws://127.0.0.1:9222/devtools/page/{target}")
    check("第二台裝置看到密碼頁", wait(lambda: other.js("!!document.querySelector('input[name=p]')")))
    other.js(f"const f = document.forms[0]; f.p.value = '{PASSWORD}'; f.requestSubmit()")
    check("第二台裝置收到影像", wait(lambda: other.js("document.getElementById('screen')?.videoWidth"), 30)
          and frames_advance(other))
    check("第一台沒有被踢掉", frames_advance(page) and page.js("document.getElementById('connection').hidden"))
    for name, viewer in (("第一台", page), ("第二台", other)):
        check(f"{name}顯示另有裝置在操作",
              wait(lambda: viewer.js("!document.getElementById('viewers').hidden"), 10),
              viewer.js("document.getElementById('viewers').textContent.trim()"))
    page.screenshot("viewers.png")

    events(keyboard, 0.5)
    for viewer in (page, other):
        key(viewer, "rawKeyDown", "ShiftLeft", "Shift", 16)
    key(other, "rawKeyDown", "KeyQ", "q", 81)
    got = [e[1:] for e in events(keyboard) if e[0] == EV_KEY]
    check("兩台按住的鍵", got == [(42, 1), (16, 1)], str(got))
    browser.call("Target.closeTarget", targetId=target)
    got = [e[1:] for e in events(keyboard, 8) if e[0] == EV_KEY]
    check("第二台斷線只放開它獨佔的鍵", got == [(16, 0)], str(got))
    key(page, "keyUp", "ShiftLeft", "Shift", 16)
    got = [e[1:] for e in events(keyboard) if e[0] == EV_KEY]
    check("第一台自己放開 Shift", got == [(42, 0)], str(got))
    check("第二台斷線後第一台照常", frames_advance(page))
    check("人數提示消失", wait(lambda: page.js("document.getElementById('viewers').hidden"), 15))

    made = json.loads(page.js(OFFERS))
    statuses = [(code, why) for code, why, _ in made]
    check("滿 8 條後拒絕新的", statuses == [(200, "")] * 7 + [(429, "session-limit")], str(statuses))
    check("滿額時原本的連線不受影響", frames_advance(page))
    for _, _, session in made:
        if session:
            status(page, f"/api/sessions/{session}", "DELETE")


def status(page, path, method="GET"):
    return page.js(f"fetch('{path}', {{method: '{method}'}}).then(r => r.status)")


def https(port, path, data=None, cookie=None):
    """不經瀏覽器打 agent，回傳 (狀態, 內容, Set-Cookie)。"""
    headers = {"Content-Type": "application/json", **({"Cookie": cookie} if cookie else {})}
    request = urllib.request.Request(f"https://127.0.0.1:{port}{path}", data=data, headers=headers)
    try:
        with urllib.request.urlopen(request, context=ssl._create_unverified_context(), timeout=20) as r:
            return r.status, r.read(), r.headers.get("Set-Cookie", "")
    except urllib.error.HTTPError as e:
        return e.code, e.read(), ""


def test_limits(agent_env, procs):
    big = json.dumps({"token": "x" * 5000}).encode()
    check("超過 4096 的登入內容被拒", https(7444, "/api/auth", big)[0] == 413)
    procs.append(spawn("agent-nofiles", [f"{BUILD}/tailremoted", "serve", "--screen", "--no-files",
                                         "--listen", "127.0.0.1", "--port", "7445"], **agent_env))
    login = json.dumps({"token": PASSWORD}).encode()
    cookie = wait(lambda: https(7445, "/api/auth", login)[2]).split(";")[0]
    for path, data in (("/api/files/download?token=x", None), ("/api/files/upload", b"x"),
                       ("/api/%66iles/upload", b"x"), ("/api/%75pdate/install", b"")):
        code, body, _ = https(7445, path, data, cookie)
        check(f"--no-files 擋下 {path}", code == 403, f"{code} {body[:80]}")
    check("--no-files 不影響其他畫面端點", https(7445, "/api/status", cookie=cookie)[0] == 200)


SQUATTER = """
import socket
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", 7442))
s.listen()
print("listening", flush=True)
while True:
    c = s.accept()[0]
    c.settimeout(2)
    try:
        print(c.recv(65536), flush=True)
    except OSError:
        pass
"""


def test_squatter(page, script, procs):
    """主機停掉後由別的使用者佔住 7442，agent 不能把權杖送過去。"""
    old = open(f"{RUN}/token").read().split()[0]
    script.send_signal(signal.SIGSTOP)  # 先別讓啟動腳本把主機開回來
    try:
        for pid in open(f"/proc/{script.pid}/task/{script.pid}/children").read().split():
            if b"up\0--direct" in open(f"/proc/{pid}/cmdline", "rb").read():
                os.kill(int(pid), signal.SIGKILL)
        time.sleep(1)
        squatter = spawn("squatter", ["setpriv", "--reuid=65534", "--regid=65534", "--clear-groups",
                                      "python3", "-c", SQUATTER])
        procs.append(squatter)
        check("別的使用者佔住 7442", wait(lambda: "listening" in open(f"{OUT}/squatter.log").read()))
        code = status(page, "/api/status")
        time.sleep(1)
        got = open(f"{OUT}/squatter.log").read()
        check("agent 不把權杖送給冒充的監聽者", code == 502 and got.strip() == "listening", f"{code} {got[:120]!r}")
        squatter.terminate()
        squatter.wait()
    finally:
        script.send_signal(signal.SIGCONT)
    check("主機開回來後恢復", wait(lambda: status(page, "/api/status") == 200, 30))
    check("主機重開換了權杖", open(f"{RUN}/token").read().split()[0] != old)


def host_home(script):
    for pid in open(f"/proc/{script.pid}/task/{script.pid}/children").read().split():
        if b"up\0--direct" in open(f"/proc/{pid}/cmdline", "rb").read():
            return [v for v in open(f"/proc/{pid}/environ", "rb").read().split(b"\0") if v.startswith(b"HOME=")]


def main():
    os.makedirs(f"{RUN}/agent", exist_ok=True)
    agent_env = {"TAILREMOTED_DIR": f"{RUN}/agent", "TAILREMOTE_TOKEN_FILE": f"{RUN}/token"}
    # 主機由啟動腳本開；假的 pgrep 讓它以為 Weston 在跑
    with open(f"{RUN}/pgrep", "w") as f:
        f.write("#!/bin/sh\necho 1\n")
    os.chmod(f"{RUN}/pgrep", 0o755)
    subprocess.run([f"{BUILD}/tailremoted", "set-password"], input=PASSWORD + "\n", text=True,
                   env={**os.environ, **agent_env}, check=True)
    procs = []
    try:
        procs.append(spawn("host", ["sh", "/tmp/host/linux/tailremote-session.sh", "root"],
                           PATH=f"{RUN}:{os.environ['PATH']}", TAILREMOTE_CAPTURE="test",
                           HOME="/nonexistent", TAILREMOTED_DIR=agent_env["TAILREMOTED_DIR"],
                           TAILREMOTE_RUN_DIR=f"{RUN}/run", TAILREMOTE_TOKEN_FILE=f"{RUN}/token",
                           TAILREMOTE_KMS_BIN=f"{BUILD}/host/tailremote", TAILREMOTE_KMS_WEB="/tmp/host/web"))
        check("啟動腳本寫出權杖", wait(lambda: os.path.getsize(f"{RUN}/token")))
        procs.append(spawn("agent", [f"{BUILD}/tailremoted", "serve", "--screen", "--listen", "127.0.0.1"], **agent_env))
        procs.append(spawn("chromium", ["chromium", "--headless=new", "--no-sandbox", "--ignore-certificate-errors",
                                        "--remote-debugging-port=9222", "--remote-allow-origins=*",
                                        "--window-size=1280,800", "about:blank"]))
        targets = wait(lambda: [t for t in json.load(urllib.request.urlopen("http://127.0.0.1:9222/json"))
                                if t["type"] == "page"])
        page = Page(targets[0]["webSocketDebuggerUrl"])
        page.call("Runtime.enable")
        page.call("Page.enable")
        page.call("Network.enable")
        page.call("Log.enable")
        time.sleep(1)

        page.call("Page.navigate", url="https://127.0.0.1:7444/")
        check("未登入看到密碼頁", wait(lambda: page.js("!!document.querySelector('input[name=p]')")))
        check("未登入打 /api/offer 被拒", status(page, "/api/offer", "POST") == 401)
        page.js(f"const f = document.forms[0]; f.p.value = '{PASSWORD}'; f.requestSubmit()")
        check("登入後載入主機的檢視器", wait(lambda: page.js("!!document.getElementById('screen')")))
        check("agent 的權杖被主機接受", status(page, "/api/status") == 200)
        ip = subprocess.check_output(["hostname", "-I"], text=True).split()[0]
        check("主機只聽本機", socket.socket().connect_ex((ip, 7442)) != 0, ip)
        check("更新端點被 agent 擋下",status(page, "/api/update/install", "POST") == 403)
        for path in ("/api/%75pdate/install", "/api/%64irect", "/%61pi/update/install"):
            check(f"編碼過的 {path} 也擋下", status(page, path, "POST") == 403)
        check("root 主機的 HOME 是 /root", host_home(procs[0]) == [b"HOME=/root"], str(host_home(procs[0])))
        test_limits(agent_env, procs)
        check("瀏覽器拿不到上游權杖", "tr_auth" not in json.dumps(page.call("Network.getCookies")))

        frames = "document.getElementById('screen').getVideoPlaybackQuality().totalVideoFrames"
        width = wait(lambda: page.js("document.getElementById('screen')?.videoWidth"), 30)
        first = page.js(frames) if width else 0
        time.sleep(3)
        second = page.js(frames) if width else 0
        check("收到 WebRTC 影像", bool(width) and second > first,
              f"videoWidth={width} frames {first} -> {second}")
        time.sleep(1)
        page.screenshot("video.png")

        token, uid = open(f"{RUN}/token").read().split()
        check("權杖檔記了主機的 uid", uid == "0", uid)
        check("主機日誌沒有權杖", token not in open(f"{OUT}/host.log").read())

        devices = wait(lambda: (d := uinput_devices()) and len(d) >= 2 and d, 10)
        check("uinput 裝置已建立", bool(devices), str(list(devices or {})))
        if devices and width:
            test_input(page, devices)
            test_viewers(page, devices)
        test_squatter(page, procs[0], procs)
        with open(f"{OUT}/console.log", "w") as f:
            f.write("\n".join(page.console))
    finally:
        for proc in procs:
            proc.terminate()
    print(f"\n{len(failures)} 項失敗" if failures else "\n全部通過")
    sys.exit(1 if failures else 0)


main()
