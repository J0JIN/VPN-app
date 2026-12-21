"""제어 서버 기기의 로컬 관리 CLI. 원격 관리 API는 없다. 인증서 발급은 openssl 명령을 부른다.

  init     --server-name 주소   사설 CA와 서버 인증서를 만든다
  approve  NAME ROLE CSR WG_PUBKEY --expect 지문 --out 인증서
           기기가 보여 준 공개키 지문(--expect)과 CSR의 공개키가 같을 때만 서명하고 등록한다.
           기기 쪽 지문: openssl pkey -in device.key -pubout -outform DER | sha256sum
  pair     CLIENT HOME
  revoke   NAME                 새 세션 발급을 멈추고 활성 세션을 끝낸다. 폐기 시각(epoch 초)을 출력한다
  list | stats                  stats는 DB의 세션 수만 보인다. 거부 수는 서버 메모리에 있어 서버의 /stats로 본다

openssl 3.0 이상이 필요하다(-noenc, x509 -req -subj).
"""
import argparse
import hashlib
import ipaddress
import json
import os
import re
import secrets
import ssl
import subprocess
import tempfile

from control.store import Store

CERT_DAYS = "825"
DEVICE_EXTENSIONS = "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=clientAuth\n"


def openssl(*args, input=None):
    return subprocess.run(["openssl", *args], check=True, capture_output=True, input=input).stdout


def public_key_sha256(csr_path):
    openssl("req", "-verify", "-noout", "-in", csr_path)  # CSR 자체 서명이 맞는지(키 소유 증명)
    public_pem = openssl("req", "-in", csr_path, "-pubkey", "-noout")
    return hashlib.sha256(openssl("pkey", "-pubin", "-outform", "DER", input=public_pem)).hexdigest()


def sign(directory, csr_path, common_name, extensions, out_path):
    """CSR의 주체와 확장은 버리고 CA가 정한 이름과 확장으로 서명한다."""
    with tempfile.NamedTemporaryFile("w", suffix=".ext") as extension_file:
        extension_file.write(extensions)
        extension_file.flush()
        openssl("x509", "-req", "-in", csr_path, "-CA", f"{directory}/ca.pem", "-CAkey", f"{directory}/ca.key",
                "-days", CERT_DAYS, "-set_serial", "0x" + secrets.token_hex(16), "-subj", f"/CN={common_name}",
                "-extfile", extension_file.name, "-out", out_path)
    with open(out_path) as certificate:
        return hashlib.sha256(ssl.PEM_cert_to_DER_cert(certificate.read())).hexdigest()


def init(directory, server_name):
    os.makedirs(directory, mode=0o700, exist_ok=True)
    if os.path.exists(f"{directory}/ca.key"):
        raise SystemExit(f"이미 초기화됨: {directory}")
    openssl("req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-noenc",
            "-keyout", f"{directory}/ca.key", "-out", f"{directory}/ca.pem", "-days", "3650",
            "-subj", "/CN=HomeVPN control CA",
            "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign")
    openssl("req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-noenc",
            "-keyout", f"{directory}/server.key", "-out", f"{directory}/server.csr", "-subj", "/CN=control")
    try:
        ipaddress.ip_address(server_name)
        alternative_name = f"IP:{server_name}"
    except ValueError:
        alternative_name = f"DNS:{server_name}"
    sign(directory, f"{directory}/server.csr", "control",
         f"basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\n"
         f"extendedKeyUsage=serverAuth\nsubjectAltName={alternative_name}\n", f"{directory}/server.pem")
    os.remove(f"{directory}/server.csr")
    Store(f"{directory}/control.db")
    # CA 키가 새면 임의 기기 인증서를 만들 수 있다(등록 대조로 거부되지만). DB에는 후보 주소가 있다.
    os.chmod(directory, 0o700)
    for name in ("ca.key", "server.key", "control.db"):
        os.chmod(f"{directory}/{name}", 0o600)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--dir", required=True)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("init").add_argument("--server-name", required=True)
    approve = commands.add_parser("approve")
    for name in ("name", "role", "csr", "wg_pubkey"):
        approve.add_argument(name)
    approve.add_argument("--expect", required=True, help="기기 화면에서 확인한 공개키 SHA-256")
    approve.add_argument("--out", required=True)
    pair = commands.add_parser("pair")
    pair.add_argument("client")
    pair.add_argument("home")
    commands.add_parser("revoke").add_argument("name")
    commands.add_parser("list")
    commands.add_parser("stats")
    args = parser.parse_args()

    os.umask(0o077)
    if args.command == "init":
        init(args.dir, args.server_name)
        return
    store = Store(f"{args.dir}/control.db")
    try:
        run(args, store)
    except ValueError as error:  # store가 거부한 관리 명령(역할 불일치, 없는 기기, 이미 폐기 등)
        raise SystemExit(f"거부: {error}") from None


def run(args, store):
    if args.command == "approve":
        if args.role not in ("client", "home"):
            raise SystemExit("ROLE은 client 또는 home")
        if not re.fullmatch(r"[A-Za-z0-9_-]{1,32}", args.name):  # 인증서 주체(-subj)에 그대로 들어간다
            raise SystemExit("NAME은 영문자, 숫자, _, - 1~32자")
        if any(device["name"] == args.name for device in store.devices()):
            raise SystemExit(f"이미 등록된 이름: {args.name}")
        if public_key_sha256(args.csr) != args.expect.lower().replace(":", ""):
            raise SystemExit("CSR의 공개키가 확인한 지문과 다름: 승인하지 않음")
        fingerprint = sign(args.dir, args.csr, args.name, DEVICE_EXTENSIONS, args.out)
        store.approve_device(args.name, args.role, fingerprint, args.wg_pubkey)
        print(f"승인: {args.name} ({args.role}), 인증서 SHA-256 {fingerprint}")
    elif args.command == "pair":
        store.approve_pair(args.client, args.home)
        print(f"쌍 승인: {args.client} ↔ {args.home}")
    elif args.command == "revoke":
        print(f"{store.revoke_device(args.name):.6f}")
    elif args.command == "list":
        print(json.dumps(store.devices(), ensure_ascii=False, indent=1))
    else:
        print(json.dumps(store.stats(), ensure_ascii=False))


if __name__ == "__main__":
    main()
