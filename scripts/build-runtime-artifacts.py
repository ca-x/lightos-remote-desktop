#!/usr/bin/env python3
"""Build all native hosts from this source tree and package the LPK runtime catalog."""
import argparse
import base64
import concurrent.futures
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import shlex
import shutil
import subprocess
import sys
import tarfile
import tomllib
import tempfile
from removal_artifacts import build_removal

repo = Path(__file__).resolve().parent.parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--config", type=Path, default=repo / ".local/runtime-build.json")
parser.add_argument("--output", type=Path, default=repo / "content/runtimes")
parser.add_argument("--experimental-linux-virtual-desktop", action="store_true", help="Also enable experimental Wayland virtual sessions alongside installed X11 desktops")
args = parser.parse_args()
configuration = json.loads(args.config.read_text()) if args.config.exists() else {}
cache = repo / ".local/runtime-build"
cache.mkdir(parents=True, exist_ok=True)
native = cache / "native"
native.mkdir(exist_ok=True)
version = tomllib.loads((repo / "Cargo.toml").read_text())["package"]["version"]
triples = {"linux-x64": "x86_64-unknown-linux-gnu", "win32-x64": "x86_64-pc-windows-msvc", "darwin-arm64": "aarch64-apple-darwin", "darwin-x64": "x86_64-apple-darwin"}
sources = [repo / "Cargo.toml", repo / "Cargo.lock", repo / "build.rs"]
sources += [repo / "scripts" / name for name in ["build-runtime-artifacts.py", "removal_artifacts.py", "build-linux-runtime.py", "build-macos-runtimes.py"]]
sources += [repo / ".github/scripts/prepare-spa-build-sdk.sh"]
sources += [repo / "scripts/build-viewer-input.py"]
for name in ["src", "crates", "web/dist", ".cargo", "native", "config", "scripts/linux-session", "adapters/gnome-input"]:
    sources += [p for p in (repo / name).rglob("*") if p.is_file() and not {"target", "__pycache__"}.intersection(p.relative_to(repo / name).parts)]
# Hyprland plugins must match the compositor ABI. The optional adapter
# is built on the target distribution with scripts/build-hyprland-cursor.sh.
cursor = configuration.get("linux", {}).get("hyprland_cursor") if args.experimental_linux_virtual_desktop else None
digest = hashlib.sha256()
if cursor:
    digest.update(b"hyprland-cursor=" + Path(cursor).read_bytes())
for path in sorted(sources):
    digest.update(str(path.relative_to(repo)).encode()); digest.update(path.read_bytes())
digest.update(b"linux-session-support=" + str(args.experimental_linux_virtual_desktop).encode())
windows_features = "bundled-jpeg,windows-consent"
digest.update(windows_features.encode())
# Only the public pin is compiled into the Windows host. A build without an
# explicit signing identity can still run but cannot issue or apply updates.
signing_key = configuration.get("windows", {}).get("update_signing_key")
update_pin = ""
if signing_key:
    signing_key = Path(signing_key).expanduser().resolve(strict=True)
    if signing_key.is_relative_to(repo) or (os.name != "nt" and signing_key.stat().st_mode & 0o077):
        raise ValueError("use an owner-only Ed25519 key outside the repository")
    spki = subprocess.check_output(["openssl", "pkey", "-in", signing_key, "-pubout", "-outform", "DER"])
    if len(spki) != 44 or not spki.startswith(bytes.fromhex("302a300506032b6570032100")):
        raise ValueError("the Windows update signing key must be Ed25519")
    update_pin = base64.b64encode(spki[-32:]).decode("ascii")
    digest.update(spki)

def sign_service(binary, sha):
    revision = int((repo / "config/windows-service-revision").read_text())
    data = binary.read_bytes()
    if hashlib.sha256(data).hexdigest() != sha or not data.startswith(b"MZ") or len(data) > 64 << 20:
        raise ValueError("invalid Windows service binary")
    message = b"lightos/windows-consent/win32-x64/v1\x00" + bytes([revision]) + bytes.fromhex(sha)
    with tempfile.TemporaryDirectory() as directory:
        payload = Path(directory) / "service"
        payload.write_bytes(message)
        signature = subprocess.check_output(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", signing_key, "-in", payload])
        public = Path(directory) / "key.der"
        public.write_bytes(spki)
        sig = Path(directory) / "signature"
        sig.write_bytes(signature)
        subprocess.run(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin", "-inkey", public, "-keyform", "DER",
                        "-in", payload, "-sigfile", sig], check=True)
    return {"revision": revision, "signature": base64.b64encode(signature).decode("ascii")}

fingerprint = digest.hexdigest()

def run(command, *, environment=None, cwd=repo, capture=False):
    return subprocess.run(command, cwd=cwd, env=environment, text=True, stdout=subprocess.PIPE if capture else None, check=True)

def cached(target):
    try:
        record = json.loads((native / target / ".build.json").read_text())
        binary = native / target / record["binary"]
        return record["fingerprint"] == fingerprint and record.get("identity", "-") == configuration.get("macos", {}).get("identity", "-") and bool(record.get("files")) and all(hashlib.sha256((native / target / name).read_bytes()).hexdigest() == sha for name, sha in record["files"].items())
    except (OSError, KeyError, ValueError): return False

def record(target):
    directory = native / target
    entry = "Lazycat Remote.app/Contents/MacOS/lightos-remoted" if target.startswith("darwin") else "lightos-remoted" + (".exe" if target.startswith("win32") else "")
    files = {str(p.relative_to(directory)): hashlib.sha256(p.read_bytes()).hexdigest() for p in directory.rglob("*") if p.is_file() and not p.name.startswith(".")}
    sha = files[entry]
    (directory / ".build.json").write_text(json.dumps({"fingerprint": fingerprint, "binary": entry, "sha256": sha, "files": files, "identity": configuration.get("macos", {}).get("identity", "-")}))

def build_linux():
    if cached("linux-x64"): return
    options = configuration.get("linux", {})
    command = options.get("command", ["python3", str(repo / "scripts/build-linux-runtime.py")])
    # A build command must return its actual output path; never consume PC repository binaries.
    result = run(command, capture=True)
    result = json.loads(result.stdout.strip().splitlines()[-1])
    binary = Path(result["binary"])
    directory = native / "linux-x64"
    if directory.exists(): shutil.rmtree(directory)
    directory.mkdir()
    shutil.copy2(binary, directory / "lightos-remoted")
    shutil.copy2(result["input"], directory / "lightos-input-capture")
    shutil.copy2(Path(result["input"]).with_name("NOTICE.input.txt"), directory / "NOTICE.input.txt")
    support = directory / "session-support"
    (support / "config").mkdir(parents=True)
    shutil.copy2(repo / "config/90-lightos-audio.conf", support / "config")
    for name in ("session.sh", "setup-dependencies.sh"):
        shutil.copy2(repo / "scripts/linux-session" / name, support / name)
        (support / name).chmod(0o755)
    if args.experimental_linux_virtual_desktop:
        for name in ("resize-nested.sh", "sync-wayland-activation.py"):
            shutil.copy2(repo / "scripts/linux-session" / name, support / name)
            (support / name).chmod(0o755)
        shutil.copytree(repo / "adapters/gnome-input", support / "gnome-input")
        (support / "wayland.enabled").write_text("1\n")
    if cursor:
        shutil.copyfile(cursor, directory / "lightos-cursor.so")
        (directory / "lightos-cursor.so").chmod(0o644)
    record("linux-x64")

def build_windows():
    if cached("win32-x64") and (native / "removed/win32-x64.tar.gz").is_file() and (native / "removed/win32-x64.json").is_file(): return
    environment = dict(os.environ)
    environment.update(TURBOJPEG_SOURCE="vendor", TURBOJPEG_STATIC="1", RUSTFLAGS="-C target-feature=+crt-static -C link-arg=/NODEFAULTLIB:msvcrt -C link-arg=/NODEFAULTLIB:vcruntime -C link-arg=/DEFAULTLIB:libcmt -C link-arg=/DEFAULTLIB:libvcruntime")
    tools = configuration.get("windows", {}).get("compiler_directory")
    if tools:
        environment["PATH"] = str(Path(tools) / "bin") + os.pathsep + environment.get("PATH", "")
        environment["LD_LIBRARY_PATH"] = str(Path(tools) / "lib") + os.pathsep + environment.get("LD_LIBRARY_PATH", "")
    environment["CARGO_TARGET_DIR"] = str(cache / "windows-target")
    environment["LIGHTOS_WINDOWS_UPDATE_PIN"] = update_pin
    command = ["cargo", "build"] if platform.system() == "Windows" else ["cargo", "xwin", "build"]
    run(command + ["--release", "--locked", "--target", triples["win32-x64"], "--features", windows_features, "--bin", "lightos-remoted", "--bin", "lightos-vdd-uninstalled"], environment=environment)
    directory = native / "win32-x64"
    if directory.exists(): shutil.rmtree(directory)
    directory.mkdir()
    products = cache / "windows-target/x86_64-pc-windows-msvc/release"
    shutil.copy2(products / "lightos-remoted.exe", directory / "lightos-remoted.exe")
    shutil.copy2(repo / "native/mttvdd/LICENSE", directory / "NOTICE.MttVDD.txt")
    build_removal(repo, native / "removed", "win32-x64", windows_binary=products / "lightos-vdd-uninstalled.exe")
    run([sys.executable, str(repo / "scripts/build-viewer-input.py"), "--target", "win32-x64", "--output", str(directory / "lightos-input-capture.exe")], environment=environment)
    record("win32-x64")

def build_macos():
    if all(cached(t) and (native / "removed" / (t + ".tar.gz")).exists() for t in ("darwin-arm64", "darwin-x64")): return
    options = configuration.get("macos", {})
    identity = options.get("identity", "-")
    if platform.system() == "Darwin":
        run(["python3", str(repo / "scripts/build-macos-runtimes.py"), "--source", str(repo), "--output", str(native), "--version", version, "--identity", identity])
    else:
        host = options.get("host")
        if not host: raise RuntimeError("All-platform LPK builds require macos.host in .local/runtime-build.json (Swift and the macOS SDK need a native Mac worker)")
        port = str(options.get("port", 22))
        ssh_options = options.get("ssh_options", [])
        remote = "/tmp/lazycat-remote-lpk-build/" + fingerprint[:20]
        ssh = ["ssh", *ssh_options, "-p", port, host]
        run(ssh + ["mkdir -p " + shlex.quote(remote)])
        source_archive = cache / "source.tar.gz"
        with tarfile.open(source_archive, "w:gz") as archive:
            for name in ["Cargo.toml", "Cargo.lock", "build.rs", "src", "crates", "native", "web/dist", "scripts/build-viewer-input.py", "scripts/build-macos-runtimes.py", "scripts/removal_artifacts.py"]:
                archive.add(repo / name, arcname=name, filter=lambda item: None if "target" in Path(item.name).parts else item)
        run(["scp", *ssh_options, "-P", port, str(source_archive), host + ":" + remote + "/source.tar.gz"])
        body = "set -eu; cd " + shlex.quote(remote) + "; tar -xzf source.tar.gz; python3 scripts/build-macos-runtimes.py --source . --output artifacts --version " + shlex.quote(version) + " --identity " + shlex.quote(identity)
        run(ssh + [body])
        # Transfer one archive over the command channel. Some device SSH
        # gateways close recursive SFTP sessions while copying app bundles.
        downloaded = cache / "macos-artifacts.tar.gz"
        with downloaded.open("wb") as output:
            subprocess.run(ssh + ["COPYFILE_DISABLE=1 tar -czf - -C " + shlex.quote(remote + "/artifacts") + " darwin-arm64 darwin-x64 removed"], stdout=output, check=True)
        staged = cache / "macos-extracted"
        if staged.exists(): shutil.rmtree(staged)
        staged.mkdir()
        with tarfile.open(downloaded) as archive:
            archive.extractall(staged, filter="data")
        for target in ["darwin-arm64", "darwin-x64", "removed"]:
            if (native / target).exists(): shutil.rmtree(native / target)
            shutil.move(str(staged / target), str(native / target))
        staged.rmdir()
    record("darwin-arm64"); record("darwin-x64")

with concurrent.futures.ThreadPoolExecutor(max_workers=3) as pool:
    futures = [pool.submit(build_linux), pool.submit(build_windows), pool.submit(build_macos)]
    for future in futures: future.result()

args.output.mkdir(parents=True, exist_ok=True)
index = {"version": version, "source_fingerprint": fingerprint, "targets": {}, "removed": {}}
for target, triple in triples.items():
    directory = native / target
    removed = native / "removed"
    if target == "linux-x64":
        build_removal(repo, removed, target)
    index["removed"][target] = json.loads((removed / (target + ".json")).read_text())
    shutil.copy2(removed / (target + ".tar.gz"), args.output / ("removed-" + target + ".tar.gz"))
    build = json.loads((directory / ".build.json").read_text())
    artifact = {"target": target, "version": version, "binary": build["binary"], "sha256": build["sha256"], "runtime_protocol": 2, "source_fingerprint": fingerprint}
    if target == "linux-x64":
        artifact["virtual_fallback"] = True
    team = directory / ".signing-team"
    if team.exists(): artifact["signing_team"] = team.read_text().strip()
    runtime_notices = cache / (target + "-NOTICE.txt")
    features = windows_features if target == "win32-x64" else ("bundled-jpeg,portal" if target.startswith("linux") else "bundled-jpeg")
    run(["python3", str(repo / "scripts/runtime-notices.py"), str(runtime_notices), "--target", triple, "--features", features])
    files = {str(p.relative_to(directory)): p for p in directory.rglob("*") if p.is_file() and not p.name.startswith(".")}
    files.update({"LICENSE": repo / "LICENSE", "NOTICE.frontend.txt": repo / "web/dist/NOTICE.frontend.txt", "NOTICE.runtime.txt": runtime_notices})
    archive_path = args.output / (target + ".tar.gz")
    with archive_path.open("wb") as raw, gzip.GzipFile(filename="", fileobj=raw, mode="wb", mtime=0, compresslevel=6) as compressed, tarfile.open(fileobj=compressed, mode="w|", format=tarfile.USTAR_FORMAT) as archive:
        manifest = json.dumps(artifact, sort_keys=True).encode()
        info = tarfile.TarInfo("manifest.json"); info.size = len(manifest); info.mode = 0o644
        archive.addfile(info, io.BytesIO(manifest))
        for name, path in sorted(files.items()):
            info = tarfile.TarInfo(name); info.size = path.stat().st_size; info.mode = 0o755 if path.stat().st_mode & 0o111 else 0o644
            with path.open("rb") as content: archive.addfile(info, content)
    artifact.update(archive_sha256=hashlib.sha256(archive_path.read_bytes()).hexdigest(), archive_size=archive_path.stat().st_size,
        download_path=f"/api/runtimes/{target}/{archive_path.stat().st_size}-{artifact['sha256'][:12]}.tar.gz")
    if target == "win32-x64" and signing_key:
        index["windows_service"] = sign_service(directory / build["binary"], build["sha256"])
    index["targets"][target] = artifact
    print(f"{target}: {version}, {artifact['archive_size']} compressed bytes", flush=True)
(args.output / "index.json").write_text(json.dumps(index, indent=2) + "\n")
