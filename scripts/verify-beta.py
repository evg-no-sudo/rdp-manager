"""Compare the public GitHub prerelease to signed local packages."""
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import urllib.request

version, directory = sys.argv[1:]
if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+-(rc|beta)\.[0-9]+", version):
    sys.exit("Expected a release candidate or beta version")
dist = Path(directory)
tag = "v" + version
url = f"https://api.github.com/repos/evg-no-sudo/rdp-manager/releases/tags/{tag}"
with urllib.request.urlopen(url, timeout=30) as response:
    release = json.load(response)
if release["tag_name"] != tag or release["draft"] or not release["prerelease"]:
    sys.exit("Expected a published prerelease")
key = Path(__file__).resolve().parents[1] / "data/release-signing-public.pem"
subprocess.run(["openssl", "pkeyutl", "-verify", "-pubin", "-rawin", "-inkey", key,
                "-in", "SHA256SUMS", "-sigfile", "SHA256SUMS.sig"], cwd=dist, check=True)
subprocess.run(["sha256sum", "--strict", "-c", "SHA256SUMS"], cwd=dist, check=True)
image = f"rdp-manager_{version}_x86_64.AppImage"
expected = {f"rdp-manager_{version}_{os}_amd64.deb"
            for os in ("debian12", "debian13", "ubuntu24.04", "ubuntu26.04")}
expected.update([image, image + ".sha256", "SHA256SUMS", "SHA256SUMS.sig"])
arch = f"rdp-manager-{version.replace('-','')}-1-x86_64.pkg.tar.zst"
if (dist / arch).is_file():
    expected.add(arch)
for asset in release["assets"]:
    name = asset["name"]
    if name not in expected or asset["state"] != "uploaded":
        sys.exit(f"Unexpected or incomplete upload: {name}")
    expected.remove(name)
    path = dist / name
    digest = "sha256:" + hashlib.sha256(path.read_bytes()).hexdigest()
    if asset["size"] != path.stat().st_size or asset["digest"] != digest:
        sys.exit(f"Mismatch: {name}")
if expected:
    sys.exit(f"Missing assets: {expected}")
print("Verified all release assets:", release["html_url"])
