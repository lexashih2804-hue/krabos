#!/usr/bin/env python3
"""Authenticode PE/COFF signer for KrabOS UEFI images (Secure Boot).

Uses only `cryptography` + stdlib. Signs PE32/PE32+ images by appending a
WIN_CERTIFICATE with a PKCS#7 SignedData blob (sha256 + RSA PKCS#1 v1.5)
following the Microsoft Authenticode PE specification (same layout as
sbsign / signtool / osslsigncode).

Keys live in keys/ (generated on first run, reused afterwards so the cert
enrolled in the firmware's Secure Boot db stays valid):
  keys/krabos_secureboot.key.pem   RSA-2048 private key
  keys/krabos_secureboot.crt.pem   self-signed code-signing certificate

Artifacts for enrolling the certificate into firmware Secure Boot db are
written to dist/secureboot/ (KrabOS.cer, KrabOS.esl, README.txt).

Override the key material with KRABOS_SIGN_KEY / KRABOS_SIGN_CERT (PEM paths).

Usage:
  python scripts/krabos_sign.py dist/BOOTX64.EFI dist/INSTALLER.EFI
  python scripts/krabos_sign.py --verify dist/BOOTX64.EFI
  python scripts/krabos_sign.py --export-only
"""

import hashlib
import os
import struct
import sys
import uuid
from datetime import datetime, timezone
from pathlib import Path

from cryptography import x509
from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import padding, rsa
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID

ROOT = Path(__file__).resolve().parent.parent
KEY_DIR = ROOT / "keys"
KEY_PATH = KEY_DIR / "krabos_secureboot.key.pem"
CERT_PATH = KEY_DIR / "krabos_secureboot.crt.pem"
SB_DIR = ROOT / "dist" / "secureboot"

# Owner GUID for the db entry and EFI_CERT_X509_GUID from the UEFI spec.
OWNER_GUID = uuid.UUID("4b524142-4f53-0005-0000-000000000001")
EFI_CERT_X509_GUID = uuid.UUID("a5c059a1-94e4-4aa7-87b5-ab155c2bf072")

# OIDs as raw DER content bytes (no tag/length).
OID_SIGNED_DATA = "2a864886f70d010702"          # 1.2.840.113549.1.7.2
OID_SHA256 = "608648016503040201"                # 2.16.840.1.101.3.4.2.1
OID_RSA_ENCRYPTION = "2a864886f70d010101"        # 1.2.840.113549.1.1.1
OID_ATTR_CONTENT_TYPE = "2a864886f70d010903"     # 1.2.840.113549.1.9.3
OID_ATTR_MESSAGE_DIGEST = "2a864886f70d010904"   # 1.2.840.113549.1.9.4
OID_ATTR_SIGNING_TIME = "2a864886f70d010905"     # 1.2.840.113549.1.9.5
OID_SPC_INDIRECT_DATA = "2b060104018237020104"   # 1.3.6.1.4.1.311.2.1.4
OID_SPC_PE_IMAGE_DATA = "2b06010401823702010f"   # 1.3.6.1.4.1.311.2.1.15
OID_SPC_STATEMENT_TYPE = "2b06010401823702010b"  # 1.3.6.1.4.1.311.2.1.11
OID_SPC_SP_OPUS_INFO = "2b06010401823702010c"    # 1.3.6.1.4.1.311.2.1.12
OID_SPC_INDIVIDUAL_PURPOSE = "2b060104018237020115"  # 1.3.6.1.4.1.311.2.1.21


# --------------------------------------------------------------------------
# Minimal DER encoder
# --------------------------------------------------------------------------

def der_len(n: int) -> bytes:
    if n < 0x80:
        return bytes([n])
    raw = n.to_bytes((n.bit_length() + 7) // 8, "big")
    return bytes([0x80 | len(raw)]) + raw


def der_tlv(tag: int, content: bytes) -> bytes:
    return bytes([tag]) + der_len(len(content)) + content


def der_seq(*items: bytes) -> bytes:
    return der_tlv(0x30, b"".join(items))


def der_set(*items: bytes) -> bytes:
    return der_tlv(0x31, b"".join(sorted(items)))


def der_oid(hex_content: str) -> bytes:
    return der_tlv(0x06, bytes.fromhex(hex_content))


def der_null() -> bytes:
    return b"\x05\x00"


def der_int(n: int) -> bytes:
    if n < 0:
        raise ValueError("negative integer not supported")
    raw = b"\x00" if n == 0 else n.to_bytes((n.bit_length() + 7) // 8, "big")
    if raw[0] & 0x80:
        raw = b"\x00" + raw
    return der_tlv(0x02, raw)


def der_time(dt: datetime) -> bytes:
    if 1950 <= dt.year <= 2049:
        return der_tlv(0x17, dt.strftime("%y%m%d%H%M%SZ").encode("ascii"))
    return der_tlv(0x18, dt.strftime("%Y%m%d%H%M%SZ").encode("ascii"))


# --------------------------------------------------------------------------
# Key material
# --------------------------------------------------------------------------

def generate_material() -> tuple[rsa.RSAPrivateKey, x509.Certificate]:
    key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    name = x509.Name([
        x509.NameAttribute(NameOID.ORGANIZATION_NAME, "KrabOS"),
        x509.NameAttribute(NameOID.COMMON_NAME, "KrabOS Secure Boot Signing"),
    ])
    cert = (
        x509.CertificateBuilder()
        .subject_name(name)
        .issuer_name(name)
        .public_key(key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(datetime(2020, 1, 1, tzinfo=timezone.utc))
        .not_valid_after(datetime(2099, 12, 31, 23, 59, 59, tzinfo=timezone.utc))
        .add_extension(x509.BasicConstraints(ca=False, path_length=None), critical=True)
        .add_extension(
            x509.KeyUsage(
                digital_signature=True,
                content_commitment=False,
                key_encipherment=False,
                data_encipherment=False,
                key_agreement=False,
                key_cert_sign=False,
                crl_sign=False,
                encipher_only=False,
                decipher_only=False,
            ),
            critical=True,
        )
        .add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.CODE_SIGNING]), critical=False)
        .add_extension(x509.SubjectKeyIdentifier.from_public_key(key.public_key()), critical=False)
        .sign(key, hashes.SHA256())
    )
    return key, cert


def load_material(create: bool = True) -> tuple[rsa.RSAPrivateKey, x509.Certificate]:
    env_key = os.environ.get("KRABOS_SIGN_KEY")
    env_cert = os.environ.get("KRABOS_SIGN_CERT")
    if env_key or env_cert:
        if not (env_key and env_cert):
            raise SystemExit("Set both KRABOS_SIGN_KEY and KRABOS_SIGN_CERT (PEM paths)")
        key = serialization.load_pem_private_key(Path(env_key).read_bytes(), password=None)
        cert = x509.load_pem_x509_certificate(Path(env_cert).read_bytes())
        return key, cert

    if not (KEY_PATH.exists() and CERT_PATH.exists()):
        if not create:
            raise SystemExit(f"Missing signing key material: {KEY_PATH} / {CERT_PATH}")
        key, cert = generate_material()
        KEY_DIR.mkdir(parents=True, exist_ok=True)
        KEY_PATH.write_bytes(
            key.private_bytes(
                serialization.Encoding.PEM,
                serialization.PrivateFormat.PKCS8,
                serialization.NoEncryption(),
            )
        )
        try:
            os.chmod(KEY_PATH, 0o600)
        except OSError:
            pass
        CERT_PATH.write_bytes(cert.public_bytes(serialization.Encoding.PEM))
        print(f"Generated KrabOS Secure Boot signing key: {KEY_PATH}")
    key = serialization.load_pem_private_key(KEY_PATH.read_bytes(), password=None)
    cert = x509.load_pem_x509_certificate(CERT_PATH.read_bytes())
    return key, cert


def export_secureboot(cert: x509.Certificate) -> None:
    """Write certificate + EFI_SIGNATURE_LIST + enrollment notes to dist/secureboot."""
    SB_DIR.mkdir(parents=True, exist_ok=True)
    cert_der = cert.public_bytes(serialization.Encoding.DER)
    (SB_DIR / "KrabOS.cer").write_bytes(cert_der)
    (SB_DIR / "KrabOS.crt").write_bytes(cert.public_bytes(serialization.Encoding.PEM))

    # EFI_SIGNATURE_LIST: header(28) + EFI_SIGNATURE_DATA(OwnerGUID + cert)
    sig_data = OWNER_GUID.bytes_le + cert_der
    list_size = 28 + len(sig_data)
    esl = EFI_CERT_X509_GUID.bytes_le + struct.pack("<III", list_size, 0, len(sig_data)) + sig_data
    (SB_DIR / "KrabOS.esl").write_bytes(esl)

    fp = cert.fingerprint(hashes.SHA256()).hex().upper()
    readme = f"""KrabOS Secure Boot - enrolling the KrabOS signing certificate

Files:
  KrabOS.cer  X.509 certificate (DER) to enroll into the Secure Boot "db"
  KrabOS.crt  same certificate in PEM
  KrabOS.esl  EFI_SIGNATURE_LIST for db (KeyTool.efi / efi-updatevar)
  SHA-256 fingerprint: {fp}

Both BOOTX64.EFI and INSTALLER.EFI are signed with this certificate.
The installer writes the signed bootloader to \\EFI\\BOOT\\BOOTX64.EFI.

IMPORTANT: Secure Boot trusts only keys enrolled in its database (db).
A self-signed KrabOS certificate is NOT trusted by factory firmware until
you enroll it. Microsoft-signed keys (which Windows uses) will not trust
KrabOS images; only the certificate below (or your own CA-issued cert) will.

How to enroll (pick one):
1. BIOS/UEFI Setup (most PCs, VMware UEFI):
   - Enter firmware setup -> Secure Boot -> Key Management.
   - If "Secure Boot Mode" is Custom, choose "Enroll key from file" /
     "Append from file" for db and pick KrabOS.cer from a FAT32 USB stick
     (or remount a CD-ROM/ISO copy). Keep factory keys so Windows keeps booting.
   - On a machine in Setup Mode you can instead clear/delete factory keys and
     enroll only KrabOS.cer; then Windows needs BitLocker recovery/re-enrollment.
   - Enable Secure Boot and boot KrabOS.
2. OVMF / QEMU / firmware with KeyTool.efi (Linux):
   - Copy KrabOS.esl to the EFI partition and run KeyTool.efi, or on Linux:
       efi-updatevar -f KrabOS.esl db     (works while firmware is in Setup Mode)
3. Enroll from Linux (if your distro tool accepts a raw ESL while in Setup Mode):
   - e.g. place KrabOS.esl into /var/lib/secureboot or use your firmware UI.

If your firmware only accepts signed db update packages (EFI_VARIABLE_AUTHENTICATION_2),
use its built-in "enroll from file" UI (it signs the update itself) or KeyTool.efi
in Setup Mode instead of writing variables directly from the OS.

To sign with your own certificate instead (e.g. one issued by a CA or a
Microsoft UEFI signing service), set KRABOS_SIGN_KEY and KRABOS_SIGN_CERT to PEM
files, or replace keys/krabos_secureboot.key.pem and .crt.pem, then rebuild.
"""
    (SB_DIR / "README.txt").write_text(readme, encoding="utf-8")


# --------------------------------------------------------------------------
# PE helpers
# --------------------------------------------------------------------------

def _pe_layout(data: bytes) -> tuple[int, int]:
    """Return (checksum_file_offset, cert_table_dir_entry_offset)."""
    if len(data) < 0x40 or data[:2] != b"MZ":
        raise ValueError("not a PE image (MZ header missing)")
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if pe + 24 > len(data) or data[pe:pe + 4] != b"PE\0\0":
        raise ValueError("PE signature not found")
    opt_size = struct.unpack_from("<H", data, pe + 20)[0]
    opt = pe + 24
    if opt + opt_size > len(data):
        raise ValueError("optional header exceeds file")
    magic = struct.unpack_from("<H", data, opt)[0]
    if magic == 0x20B:      # PE32+
        dd = opt + 112
    elif magic == 0x10B:    # PE32
        dd = opt + 96
    else:
        raise ValueError(f"unsupported PE optional header magic 0x{magic:x}")
    checksum_off = opt + 64
    certdir_off = dd + 4 * 8
    if certdir_off + 8 > opt + opt_size:
        raise ValueError("PE has no certificate table data directory")
    return checksum_off, certdir_off


def _pe_checksum(data: bytes | bytearray, checksum_off: int) -> int:
    total = 0
    n = len(data)
    for i in range(0, n - (n & 1), 2):
        if checksum_off <= i < checksum_off + 4:
            continue
        total += data[i] | (data[i + 1] << 8)
    if n & 1:
        total += data[-1]
    total = (total & 0xFFFF) + (total >> 16)
    total = (total & 0xFFFF) + (total >> 16)
    return (total + n) & 0xFFFFFFFF


def _image_hash(data: bytes | bytearray, checksum_off: int, certdir_off: int, cert_addr: int) -> bytes:
    h = hashlib.sha256()
    h.update(data[:checksum_off])
    h.update(data[checksum_off + 4:certdir_off])
    h.update(data[certdir_off + 8:cert_addr])
    return h.digest()


# --------------------------------------------------------------------------
# Authenticode PKCS#7
# --------------------------------------------------------------------------

def _spc_indirect_data(image_hash: bytes) -> bytes:
    # SpcPeImageData: flags = empty BIT STRING, file = SpcLink(file, empty unicode string)
    spc_pe_image_data = bytes.fromhex("3009030100a004a2028000")
    data = der_seq(der_oid(OID_SPC_PE_IMAGE_DATA), spc_pe_image_data)
    digest_info = der_seq(der_seq(der_oid(OID_SHA256), der_null()), der_tlv(0x04, image_hash))
    return der_seq(data, digest_info)


def _spc_opus_info(program_name: str = "KrabOS") -> bytes:
    # SpcSpOpusInfo { programName [0] EXPLICIT SpcString { unicode [0] IMPLICIT BMPString } }
    bmp = program_name.encode("utf-16-be")
    spc_string = der_tlv(0x80, bmp)
    return der_seq(der_tlv(0xA0, spc_string))


def _attr(oid: str, value_der: bytes) -> bytes:
    return der_seq(der_oid(oid), der_set(value_der))


def build_pkcs7(
    image_hash: bytes,
    key: rsa.RSAPrivateKey,
    cert: x509.Certificate,
    signing_time: datetime | None = None,
) -> bytes:
    sha256_alg = der_seq(der_oid(OID_SHA256), der_null())
    rsa_alg = der_seq(der_oid(OID_RSA_ENCRYPTION), der_null())
    now = signing_time or datetime.now(timezone.utc)

    spc = _spc_indirect_data(image_hash)
    # CMS digests the contents octets of the content value (without SEQUENCE tag/length).
    _, spc_s, spc_e = _read_tlv(spc, 0)
    content_digest = hashlib.sha256(spc[spc_s:spc_e]).digest()
    attrs = [
        _attr(OID_ATTR_CONTENT_TYPE, der_oid(OID_SPC_INDIRECT_DATA)),
        _attr(OID_ATTR_SIGNING_TIME, der_time(now)),
        _attr(OID_ATTR_MESSAGE_DIGEST, der_tlv(0x04, content_digest)),
        _attr(OID_SPC_STATEMENT_TYPE, der_seq(der_oid(OID_SPC_INDIVIDUAL_PURPOSE))),
        _attr(OID_SPC_SP_OPUS_INFO, _spc_opus_info()),
    ]
    attrs_content = b"".join(sorted(attrs))  # DER SET OF ordering
    attrs_set = der_tlv(0x31, attrs_content)
    signature = key.sign(attrs_set, padding.PKCS1v15(), hashes.SHA256())

    cert_der = cert.public_bytes(serialization.Encoding.DER)
    sid = der_seq(cert.issuer.public_bytes(), der_int(cert.serial_number))
    signer_info = der_seq(
        der_int(1),
        sid,
        sha256_alg,
        der_tlv(0xA0, attrs_content),  # signedAttrs [0] IMPLICIT
        rsa_alg,
        der_tlv(0x04, signature),
    )
    signed_data = der_seq(
        der_int(1),
        der_set(sha256_alg),
        der_seq(der_oid(OID_SPC_INDIRECT_DATA), der_tlv(0xA0, spc)),
        der_tlv(0xA0, cert_der),
        der_set(signer_info),
    )
    return der_seq(der_oid(OID_SIGNED_DATA), der_tlv(0xA0, signed_data))


# --------------------------------------------------------------------------
# Sign / verify
# --------------------------------------------------------------------------

def sign_bytes(data: bytes, key: rsa.RSAPrivateKey, cert: x509.Certificate,
               signing_time: datetime | None = None) -> bytes:
    checksum_off, certdir_off = _pe_layout(data)
    base = bytearray(data)

    addr, size = struct.unpack_from("<II", base, certdir_off)
    if size:
        # Strip an existing certificate table (re-signing), keep everything before it.
        if addr < certdir_off + 8 or addr + size > len(base):
            raise ValueError("existing certificate table has invalid bounds")
        del base[addr:]
    struct.pack_into("<II", base, certdir_off, 0, 0)
    struct.pack_into("<I", base, checksum_off, 0)

    # Certificate table must start on an 8-byte boundary.
    while len(base) % 8:
        base.append(0)

    image_hash = _image_hash(base, checksum_off, certdir_off, len(base))
    blob = build_pkcs7(image_hash, key, cert, signing_time)
    pad = (-len(blob)) % 8
    win_cert = struct.pack("<IHH", 8 + len(blob) + pad, 0x0200, 0x0002) + blob + b"\x00" * pad

    struct.pack_into("<II", base, certdir_off, len(base), len(win_cert))
    out = base + win_cert
    struct.pack_into("<I", out, checksum_off, _pe_checksum(out, checksum_off))
    result = bytes(out)
    verify_bytes(result, cert.public_bytes(serialization.Encoding.DER))
    return result


def _read_tlv(data: bytes, off: int) -> tuple[int, int, int]:
    """Return (tag, content_start, content_end)."""
    if off + 2 > len(data):
        raise ValueError("truncated DER")
    tag = data[off]
    first = data[off + 1]
    off += 2
    if first < 0x80:
        length = first
    else:
        n = first & 0x7F
        if n == 0 or n > 4 or off + n > len(data):
            raise ValueError("bad DER length")
        length = int.from_bytes(data[off:off + n], "big")
        off += n
    end = off + length
    if end > len(data):
        raise ValueError("truncated DER value")
    return tag, off, end


def _children(blob: bytes, start: int, end: int) -> list[tuple[int, int, int, int]]:
    """List of (tag, content_start, content_end, full_start) for a constructed value."""
    out = []
    pos = start
    while pos < end:
        tag, cs, ce = _read_tlv(blob, pos)
        out.append((tag, cs, ce, pos))
        pos = ce
    if pos != end:
        raise ValueError("DER children exceed parent")
    return out


def verify_bytes(data: bytes, expected_cert_der: bytes | None = None) -> None:
    """Raise ValueError if the embedded Authenticode signature is invalid."""
    checksum_off, certdir_off = _pe_layout(data)
    addr, size = struct.unpack_from("<II", data, certdir_off)
    if size == 0 or addr < certdir_off + 8 or addr + size > len(data):
        raise ValueError("image is not signed (no certificate table)")
    image_hash = _image_hash(data, checksum_off, certdir_off, addr)

    wlen, wrev, wtype = struct.unpack_from("<IHH", data, addr)
    if wrev != 0x0200 or wtype != 0x0002 or wlen < 8 + 32 or addr + wlen > len(data):
        raise ValueError("bad WIN_CERTIFICATE header")
    blob = data[addr + 8:addr + wlen]

    tag, s, e = _read_tlv(blob, 0)
    if tag != 0x30:
        raise ValueError("ContentInfo is not a SEQUENCE")
    ci = _children(blob, s, e)
    if len(ci) != 2 or blob[ci[0][1]:ci[0][2]].hex() != OID_SIGNED_DATA or ci[1][0] != 0xA0:
        raise ValueError("ContentInfo is not PKCS#7 SignedData")
    t, sd_s, sd_e = _read_tlv(blob, ci[1][1])
    if t != 0x30:
        raise ValueError("SignedData is not a SEQUENCE")
    sd = _children(blob, sd_s, sd_e)
    if len(sd) != 5 or sd[3][0] != 0xA0 or sd[4][0] != 0x31:
        raise ValueError("unexpected SignedData layout")

    # encapContentInfo: OID SPC_INDIRECT_DATA + [0] SpcIndirectDataContent
    ec = _children(blob, sd[2][1], sd[2][2])
    if len(ec) != 2 or blob[ec[0][1]:ec[0][2]].hex() != OID_SPC_INDIRECT_DATA or ec[1][0] != 0xA0:
        raise ValueError("unexpected encapContentInfo")
    t, spc_s, spc_e = _read_tlv(blob, ec[1][1])
    if t != 0x30 or spc_e != ec[1][2]:
        raise ValueError("unexpected SpcIndirectDataContent")

    # DigestInfo inside SpcIndirectDataContent must match the PE image hash.
    spc_kids = _children(blob, spc_s, spc_e)
    if len(spc_kids) != 2 or spc_kids[1][0] != 0x30:
        raise ValueError("unexpected SpcIndirectDataContent fields")
    di = _children(blob, spc_kids[1][1], spc_kids[1][2])
    if len(di) != 2 or di[1][0] != 0x04 or blob[di[1][1]:di[1][2]] != image_hash:
        raise ValueError("image hash does not match SpcIndirectDataContent digest")

    # Embedded signer certificate.
    cert_der = blob[sd[3][1]:sd[3][2]]
    if expected_cert_der is not None and cert_der != expected_cert_der:
        raise ValueError("embedded certificate does not match the expected certificate")
    cert = x509.load_der_x509_certificate(cert_der)

    # SignerInfo.
    signers = _children(blob, sd[4][1], sd[4][2])
    if len(signers) != 1 or signers[0][0] != 0x30:
        raise ValueError("expected exactly one SignerInfo")
    _, si_s, si_e, _ = signers[0]
    si = _children(blob, si_s, si_e)
    if len(si) != 6 or si[3][0] != 0xA0 or si[5][0] != 0x04:
        raise ValueError("unexpected SignerInfo layout")
    attrs_content = blob[si[3][1]:si[3][2]]
    signature = blob[si[5][1]:si[5][2]]

    # messageDigest attribute must equal SHA-256(SpcIndirectDataContent).
    attr_digest = None
    for _, a_s, a_e, _ in _children(blob, si[3][1], si[3][2]):
        ak = _children(blob, a_s, a_e)
        if len(ak) != 2 or ak[0][0] != 0x06 or ak[1][0] != 0x31:
            raise ValueError("bad signed attribute")
        if blob[ak[0][1]:ak[0][2]].hex() == OID_ATTR_MESSAGE_DIGEST:
            set_kids = _children(blob, ak[1][1], ak[1][2])
            if len(set_kids) == 1 and set_kids[0][0] == 0x04:
                attr_digest = blob[set_kids[0][1]:set_kids[0][2]]
    if attr_digest != hashlib.sha256(blob[spc_s:spc_e]).digest():
        raise ValueError("messageDigest attribute does not match SpcIndirectDataContent")

    # RSA PKCS#1 v1.5 SHA-256 over DER SET OF signedAttrs.
    signed_attrs = der_tlv(0x31, attrs_content)
    try:
        cert.public_key().verify(signature, signed_attrs, padding.PKCS1v15(), hashes.SHA256())
    except InvalidSignature as exc:
        raise ValueError("RSA signature verification failed") from exc


def sign_file(path: Path, key: rsa.RSAPrivateKey, cert: x509.Certificate) -> None:
    data = path.read_bytes()
    signed = sign_bytes(data, key, cert)
    path.write_bytes(signed)
    print(f"Signed {path.name}: {len(data)} -> {len(signed)} bytes (Authenticode, SHA-256/RSA, verified)")


def main(argv: list[str]) -> int:
    if "--export-only" in argv:
        key, cert = load_material(create=True)
        export_secureboot(cert)
        print(f"Wrote Secure Boot artifacts to {SB_DIR}")
        return 0

    if "--verify" in argv:
        files = [Path(a) for a in argv if a != "--verify"]
        if not files:
            print("usage: krabos_sign.py --verify <file.efi> [...]", file=sys.stderr)
            return 2
        for f in files:
            verify_bytes(f.read_bytes())
            print(f"OK: {f.name} Authenticode signature is valid")
        return 0

    files = [Path(a) for a in argv if not a.startswith("--")]
    if not files:
        print(__doc__, file=sys.stderr)
        return 2
    key, cert = load_material(create=True)
    for f in files:
        sign_file(f, key, cert)
    export_secureboot(cert)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
