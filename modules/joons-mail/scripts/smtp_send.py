#!/usr/bin/env python3
import email.utils
import fcntl
import hashlib
import json
import mimetypes
import os
import pathlib
import smtplib
import ssl
import sys
import time
from email.message import EmailMessage

CFG_PATH = pathlib.Path(os.environ.get("JOONS_MAIL_SMTP_CONFIG", "/var/lib/j3gateway/mail-smtp.json"))
LEDGER_PATH = pathlib.Path(os.environ.get("JOONS_MAIL_SEND_LEDGER", "/var/lib/j3gateway/mail-send-ledger.json"))
MAX_ATTACH_BYTES = 20 * 1024 * 1024
DEDUP_WINDOW_SECS = 600

def fail(code, msg, extra=None):
    out = {"ok": False, "error_code": code, "message": msg, "retried": False}
    if extra:
        out.update(extra)
    print(json.dumps(out, ensure_ascii=False))
    sys.exit(0)

def resolve_account(cfg, raw):
    raw_l = raw.strip().lower()
    if raw_l in cfg:
        return raw_l, cfg[raw_l]
    for aid, info in cfg.items():
        if info.get("email", "").lower() == raw_l:
            return aid, info
    return None, None

def main():
    try:
        req = json.loads(sys.stdin.read())
    except Exception as e:
        fail("INVALID_ARGUMENTS", f"invalid JSON payload: {e}")

    if req.get("approve_send") is not True:
        fail("APPROVAL_REQUIRED", "Sending email requires explicit user approval: pass approve_send=true.")

    if not CFG_PATH.is_file():
        fail("NOT_CONFIGURED", "SMTP credential config not found on this host.")

    cfg = json.loads(CFG_PATH.read_text(encoding="utf-8"))
    acc_raw = (req.get("account") or "").strip()
    if not acc_raw:
        fail("INVALID_ARGUMENTS", "account is required (e.g. acc_1..acc_5 or sender email address).")
    aid, acc = resolve_account(cfg, acc_raw)
    if not acc:
        fail("INVALID_ARGUMENTS", f"unknown sender account: {acc_raw}. Available: {', '.join(sorted(cfg.keys()))}")

    to_list = [x.strip() for x in (req.get("to") or []) if isinstance(x, str) and x.strip()]
    cc_list = [x.strip() for x in (req.get("cc") or []) if isinstance(x, str) and x.strip()]
    bcc_list = [x.strip() for x in (req.get("bcc") or []) if isinstance(x, str) and x.strip()]
    if not to_list:
        fail("INVALID_ARGUMENTS", "to must be a non-empty list of recipient email addresses.")

    subject = (req.get("subject") or "").strip()
    if not subject:
        fail("INVALID_ARGUMENTS", "subject must be a non-empty string.")

    mode = (req.get("mode") or "new").strip().lower()
    if mode not in ("new", "reply", "forward"):
        fail("INVALID_ARGUMENTS", "mode must be 'new', 'reply', or 'forward'.")
    if mode == "reply" and not subject.lower().startswith("re:"):
        subject = f"Re: {subject}"
    elif mode == "forward" and not subject.lower().startswith(("fwd:", "fw:")):
        subject = f"Fwd: {subject}"

    body = req.get("body")
    html = req.get("html")
    if not (isinstance(body, str) and body.strip()) and not (isinstance(html, str) and html.strip()):
        fail("INVALID_ARGUMENTS", "provide at least one of body (plain text) or html.")

    attach_paths = req.get("attachments") or []
    attach_items = []
    total_bytes = 0
    for ap in attach_paths:
        p = pathlib.Path(ap)
        if not p.is_file():
            fail("INVALID_ARGUMENTS", f"attachment file not found: {ap}")
        data = p.read_bytes()
        total_bytes += len(data)
        if total_bytes > MAX_ATTACH_BYTES:
            fail("INVALID_ARGUMENTS", "total attachment size exceeds 20 MiB limit.")
        ctype, _ = mimetypes.guess_type(p.name)
        maintype, subtype = (ctype or "application/octet-stream").split("/", 1)
        attach_items.append((p.name, maintype, subtype, data))

    idem_key = (req.get("idempotency_key") or "").strip()
    fp_raw = json.dumps({
        "aid": aid, "to": sorted(to_list), "cc": sorted(cc_list), "bcc": sorted(bcc_list),
        "subject": subject, "body": body or "", "html": html or "",
        "att": [[a[0], hashlib.sha256(a[3]).hexdigest()] for a in attach_items], "mode": mode,
    }, sort_keys=True)
    content_fp = hashlib.sha256(fp_raw.encode("utf-8")).hexdigest()
    now = time.time()

    LEDGER_PATH.parent.mkdir(parents=True, exist_ok=True)
    with open(LEDGER_PATH, "a+", encoding="utf-8") as lf:
        fcntl.flock(lf.fileno(), fcntl.LOCK_EX)
        lf.seek(0)
        raw_l = lf.read().strip()
        try:
            ledger = json.loads(raw_l) if raw_l else {"by_key": {}, "by_fp": {}}
        except Exception:
            ledger = {"by_key": {}, "by_fp": {}}

        if idem_key and idem_key in ledger.get("by_key", {}):
            prev = ledger["by_key"][idem_key]
            fail("DUPLICATE_SEND_BLOCKED", f"idempotency_key '{idem_key}' was already sent.", {"previous_message_id": prev.get("message_id"), "previous_sent_at": prev.get("sent_at")})
        prev_fp = ledger.get("by_fp", {}).get(content_fp)
        if prev_fp and (now - prev_fp.get("ts", 0)) < DEDUP_WINDOW_SECS:
            fail("DUPLICATE_SEND_BLOCKED", "Identical email was already sent within the last 10 minutes; pass a new idempotency_key if intentional.", {"previous_message_id": prev_fp.get("message_id"), "previous_sent_at": prev_fp.get("sent_at")})

        msg = EmailMessage()
        msg["From"] = acc["email"]
        msg["To"] = ", ".join(to_list)
        if cc_list:
            msg["Cc"] = ", ".join(cc_list)
        msg["Subject"] = subject
        msg["Date"] = email.utils.formatdate(localtime=True)
        domain = acc["email"].split("@", 1)[1]
        msg_id = email.utils.make_msgid(domain=domain)
        msg["Message-ID"] = msg_id

        in_reply_to = (req.get("in_reply_to") or "").strip()
        if in_reply_to:
            msg["In-Reply-To"] = in_reply_to
        refs = [r.strip() for r in (req.get("references") or []) if isinstance(r, str) and r.strip()]
        if in_reply_to and in_reply_to not in refs:
            refs.append(in_reply_to)
        if refs:
            msg["References"] = " ".join(refs)

        if isinstance(body, str) and body.strip() and isinstance(html, str) and html.strip():
            msg.set_content(body)
            msg.add_alternative(html, subtype="html")
        elif isinstance(html, str) and html.strip():
            msg.set_content(html, subtype="html")
        else:
            msg.set_content(body)

        for fname, maintype, subtype, data in attach_items:
            msg.add_attachment(data, maintype=maintype, subtype=subtype, filename=fname)

        all_rcpts = to_list + cc_list + bcc_list
        ctx = ssl.create_default_context()
        try:
            with smtplib.SMTP_SSL(acc["host"], int(acc["port"]), timeout=20, context=ctx) as server:
                server.login(acc["email"], acc["pw"])
                refused = server.send_message(msg, from_addr=acc["email"], to_addrs=all_rcpts) or {}
        except Exception as e:
            err_s = str(e).replace(acc["pw"], "<REDACTED>")
            fail("SMTP_SEND_ERROR", f"SMTP send failed (not retried): {type(e).__name__}: {err_s[:240]}")

        refused_map = {
            addr: {"code": int(info[0]), "message": info[1].decode("utf-8", errors="replace") if isinstance(info[1], bytes) else str(info[1])}
            for addr, info in refused.items()
        }
        accepted_count = max(0, len(all_rcpts) - len(refused_map))
        sent_at = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now))

        # Record in ledger whenever at least one recipient accepted the message so accepted recipients are never re-sent.
        if accepted_count > 0:
            rec = {"message_id": msg_id, "sent_at": sent_at, "ts": now, "account": aid}
            if idem_key:
                ledger.setdefault("by_key", {})[idem_key] = rec
            ledger.setdefault("by_fp", {})[content_fp] = rec
            ledger["by_fp"] = {k: v for k, v in ledger["by_fp"].items() if (now - v.get("ts", 0)) < 86400}
            lf.seek(0)
            lf.truncate()
            lf.write(json.dumps(ledger, indent=2) + "\n")
            lf.flush()

        if refused_map:
            if accepted_count == 0:
                fail("SMTP_ALL_RECIPIENTS_REFUSED", "All recipients were refused by the SMTP server.", {
                    "sent": False,
                    "partial_sent": False,
                    "accepted_count": 0,
                    "refused": refused_map,
                })
            fail("SMTP_PARTIAL_REFUSAL", f"{len(refused_map)} recipient(s) refused; {accepted_count} accepted (do not retry accepted recipients).", {
                "sent": False,
                "partial_sent": True,
                "accepted_count": accepted_count,
                "refused": refused_map,
                "message_id": msg_id,
                "sent_at": sent_at,
            })

    print(json.dumps({
        "ok": True,
        "sent": True,
        "account": aid,
        "from": acc["email"],
        "to": to_list,
        "cc": cc_list,
        "bcc_count": len(bcc_list),
        "accepted_count": accepted_count,
        "refused": {},
        "subject": subject,
        "mode": mode,
        "message_id": msg_id,
        "attachments_count": len(attach_items),
        "idempotency_key": idem_key or None,
        "sent_at": sent_at,
        "retried": False,
    }, ensure_ascii=False))

if __name__ == "__main__":
    main()
