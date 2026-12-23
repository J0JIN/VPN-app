"""제어 서버 기기의 로컬 관리 CLI. 원격 관리 API는 없다. 인증서 발급은 openssl 명령을 부른다.

  init     --server-name 주소   사설 CA와 서버 인증서를 만든다
  approve  NAME ROLE CSR WG_PUBKEY --expect 지문 --out 인증서
           기기가 보여 준 공개키 지문(--expect)과 CSR의 공개키가 같을 때만 서명하고 등록한다(sign + register).
           기기 쪽 지문: openssl pkey -in device.key -pubout -outform DER | sha256sum
  CA 키를 서버 밖에 둘 때는 승인을 둘로 나눈다:
  sign     NAME CSR --expect 지문 --out 인증서     CA 키가 있는 곳에서. --dir에는 ca.key, ca.pem. DB를 쓰지 않는다
  register NAME ROLE 인증서 WG_PUBKEY             서버에서. --dir의 ca.pem으로 인증서를 확인하고 지문을 등록한다
  sign-server CSR --server-name 주소 --out 인증서  CA 키가 있는 곳에서 서버 인증서(CN=control)를 서명한다
  pair     CLIENT HOME
  unpair   CLIENT HOME          기기는 두고 쌍의 승인만 취소한다. 활성 세션을 끝내고 취소 시각(epoch 초)을 출력한다
  revoke   NAME                 새 세션 발급을 멈추고 활성 세션을 끝낸다. 폐기 시각(epoch 초)을 출력한다
           서울 서버에서는 게이트웨이의 피어까지 지우는 scripts/revoke_device.py를 쓴다
  list | pairs | stats          pairs는 쌍의 승인·취소 이력(approved_at이 null이면 시각을 모름). stats는 DB의 세션 수만 보인다. 거부 수는 서버 메모리에 있어 서버의 /stats로 본다

init은 openssl 3.0 이상(-noenc)이 필요하다. sign, sign-server, register는 1.1.1에서도 된다(Windows의 Git 동봉 openssl).
CSR의 주체는 CN=<이름>이어야 한다. 서명은 CSR의 주체가 CA가 정한 이름과 같을 때만 하고, 확장은 CA가 정한 것만 넣는다.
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


def subject(kind, path):
    """CSR(kind=req)이나 인증서(kind=x509)의 주체. 예: CN=cli"""
    return openssl(kind, "-in", path, "-noout", "-subject", "-nameopt", "RFC2253").decode().strip().removeprefix("subject=")


def certificate_sha256(path):
    with open(path) as certificate:
        return hashlib.sha256(ssl.PEM_cert_to_DER_cert(certificate.read())).hexdigest()


def sign(directory, csr_path, common_name, extensions, out_path):
    """CSR의 주체가 CA가 정한 이름일 때만, CA가 정한 확장으로 서명한다(CSR이 요청한 확장은 x509 -req가 버린다).
    주체를 덮어쓰는 x509 -subj는 openssl 1.1.1에 없어 대조로 대신한다."""
    if not os.path.exists(f"{directory}/ca.key"):
        raise SystemExit(f"CA 키 없음: {directory}/ca.key. CA 키가 서버 밖에 있으면 서버에서는 register를 쓴다")
    if subject("req", csr_path) != f"CN={common_name}":
        raise SystemExit(f"CSR의 주체가 CN={common_name}이 아님: 서명하지 않음")
    # Windows에서는 열린 임시 파일을 다른 프로세스가 열 수 없어 디렉터리를 쓴다.
    with tempfile.TemporaryDirectory() as temporary:
        extension_path = os.path.join(temporary, "extensions")
        with open(extension_path, "w") as extension_file:
            extension_file.write(extensions)
        openssl("x509", "-req", "-in", csr_path, "-CA", f"{directory}/ca.pem", "-CAkey", f"{directory}/ca.key",
                "-days", CERT_DAYS, "-set_serial", "0x" + secrets.token_hex(16),
                "-extfile", extension_path, "-out", out_path)
    return certificate_sha256(out_path)


def server_extensions(server_name):
    try:
        ipaddress.ip_address(server_name)
        alternative_name = f"IP:{server_name}"
    except ValueError:
        alternative_name = f"DNS:{server_name}"
    return (f"basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\n"
            f"extendedKeyUsage=serverAuth\nsubjectAltName={alternative_name}\n")


def sign_device(directory, name, csr_path, expected_fingerprint, out_path):
    check_name(name)
    if public_key_sha256(csr_path) != expected_fingerprint.lower().replace(":", ""):
        raise SystemExit("CSR의 공개키가 확인한 지문과 다름: 승인하지 않음")
    return sign(directory, csr_path, name, DEVICE_EXTENSIONS, out_path)


def check_name(name):
    if not re.fullmatch(r"[A-Za-z0-9_-]{1,32}", name):  # 인증서 주체에 그대로 들어간다
        raise SystemExit("NAME은 영문자, 숫자, _, - 1~32자")


def check_new_device(store, name, role):
    if role not in ("client", "home"):
        raise SystemExit("ROLE은 client 또는 home")
    check_name(name)
    if any(device["name"] == name for device in store.devices()):
        raise SystemExit(f"이미 등록된 이름: {name}")


def register(store, directory, name, role, certificate_path, wg_pubkey):
    """CA 키 없이 등록한다. 이 CA가 서명한 기기 인증서이고 이름이 같을 때만 지문을 넣는다."""
    check_new_device(store, name, role)
    open(certificate_path).close()  # 읽을 수 없는 파일을 "다른 CA"로 잘못 알리지 않게 먼저 연다
    try:
        openssl("verify", "-CAfile", f"{directory}/ca.pem", "-purpose", "sslclient", certificate_path)
    except subprocess.CalledProcessError as error:
        reason = last_line(error.stdout + error.stderr)
        raise SystemExit(f"이 CA가 서명한 기기 인증서가 아님({reason}): 등록하지 않음") from None
    if subject("x509", certificate_path) != f"CN={name}":
        raise SystemExit(f"인증서의 주체가 CN={name}이 아님: 등록하지 않음")
    fingerprint = certificate_sha256(certificate_path)
    store.approve_device(name, role, fingerprint, wg_pubkey)
    return fingerprint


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
    sign(directory, f"{directory}/server.csr", "control", server_extensions(server_name), f"{directory}/server.pem")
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
    sign_command = commands.add_parser("sign")
    sign_command.add_argument("name")
    sign_command.add_argument("csr")
    sign_command.add_argument("--expect", required=True, help="기기 화면에서 확인한 공개키 SHA-256")
    sign_command.add_argument("--out", required=True)
    register_command = commands.add_parser("register")
    for name in ("name", "role", "certificate", "wg_pubkey"):
        register_command.add_argument(name)
    sign_server = commands.add_parser("sign-server")
    sign_server.add_argument("csr")
    sign_server.add_argument("--server-name", required=True)
    sign_server.add_argument("--out", required=True)
    pair = commands.add_parser("pair")
    pair.add_argument("client")
    pair.add_argument("home")
    unpair = commands.add_parser("unpair")
    unpair.add_argument("client")
    unpair.add_argument("home")
    commands.add_parser("revoke").add_argument("name")
    commands.add_parser("list")
    commands.add_parser("pairs")
    commands.add_parser("stats")
    args = parser.parse_args()

    os.umask(0o077)
    try:
        run(args)
    except ValueError as error:  # store가 거부한 관리 명령(역할 불일치, 없는 기기, 이미 폐기 등), 잘못된 PEM
        raise SystemExit(f"거부: {error}") from None
    except subprocess.CalledProcessError as error:
        raise SystemExit(f"openssl 실패: {last_line(error.stderr)}") from None
    except OSError as error:  # 없거나 읽을 수 없는 파일
        raise SystemExit(f"파일 오류: {error}") from None


def last_line(output):
    lines = (output or b"").decode(errors="replace").strip().splitlines()
    return lines[-1] if lines else "알 수 없음"


def run(args):
    if args.command == "init":
        init(args.dir, args.server_name)
        return
    # CA 키가 있는 곳의 명령은 DB를 만들지 않는다.
    if args.command == "sign":
        print(f"서명: {args.name}, 인증서 SHA-256 {sign_device(args.dir, args.name, args.csr, args.expect, args.out)}")
        return
    if args.command == "sign-server":
        print(f"서버 인증서 서명: {args.server_name}, SHA-256 "
              f"{sign(args.dir, args.csr, 'control', server_extensions(args.server_name), args.out)}")
        return
    store = Store(f"{args.dir}/control.db")
    if args.command == "approve":
        check_new_device(store, args.name, args.role)
        sign_device(args.dir, args.name, args.csr, args.expect, args.out)
        fingerprint = register(store, args.dir, args.name, args.role, args.out, args.wg_pubkey)
        print(f"승인: {args.name} ({args.role}), 인증서 SHA-256 {fingerprint}")
    elif args.command == "register":
        fingerprint = register(store, args.dir, args.name, args.role, args.certificate, args.wg_pubkey)
        print(f"등록: {args.name} ({args.role}), 인증서 SHA-256 {fingerprint}")
    elif args.command == "pair":
        store.approve_pair(args.client, args.home)
        print(f"쌍 승인: {args.client} ↔ {args.home}")
    elif args.command == "unpair":
        print(f"{store.revoke_pair(args.client, args.home):.6f}")
    elif args.command == "revoke":
        print(f"{store.revoke_device(args.name):.6f}")
    elif args.command == "list":
        print(json.dumps(store.devices(), ensure_ascii=False, indent=1))
    elif args.command == "pairs":
        print(json.dumps(store.pairs(), ensure_ascii=False, indent=1))
    else:
        print(json.dumps(store.stats(), ensure_ascii=False))


if __name__ == "__main__":
    main()
