---
title: S/MIME signing and encryption
description: Import certificates, sign or encrypt outgoing mail, and verify or decrypt messages in MailX.
---

# S/MIME signing and encryption

[简体中文](../zh-CN/smime.md) | English

MailX supports S/MIME 3.2 (RFC 5751) independently of the TLS connection used to send or receive mail. Ordinary messages behave as before; S/MIME is off by default.

## Import certificates

Open **Settings → Mail encryption → S/MIME certificates**. Import one of:

- **PEM**: a certificate chain, optionally with a separate PEM private key. Encrypted PEM keys require their password.
- **DER**: a certificate, optionally with a separate DER private key.
- **PFX / P12**: a complete archive containing the certificate, private key and optional chain. Enter its password when required.

For your own identity, import the private key as well. To receive encrypted mail from someone else, import that person's **public certificate only**; leave the private-key field empty. The certificate must contain your recipient's email address in its Subject Alternative Name (older certificates may use the subject common name), be currently valid, and permit email protection / key encipherment or key agreement.

Enable **Trusted CA certificate** only for a CA certificate you intend to trust. Import the issuing CA chain when your correspondent uses a private or organizational CA. Certificates from a public CA are checked against the operating system trust store.

Private keys are encrypted before being stored locally. Their protection passwords live in the operating system secret store. MailX never displays an imported password or private key and offers no private-key export. You can copy the public PEM certificate chain to share with others. Keep a secure backup of your original identity: deleting it in MailX also deletes its local private key.

## Send signed or encrypted mail

In the composer, open the **S/MIME** menu and choose:

- **Sign**: proves that the content was signed by your certificate's private key.
- **Encrypt**: encrypts for every To, Cc and Bcc recipient and for you, so your Sent copy remains readable.
- **Sign and encrypt**: signs first, then encrypts the complete signed message.
- **Off**: sends normally.

Choose SHA-256, SHA-384 or SHA-512 for the signature digest, and AES-128-CBC or AES-256-CBC for content encryption. S/MIME and OpenPGP are mutually exclusive for one message.

If any recipient lacks a usable encryption certificate, MailX blocks the send and names the missing addresses. It never falls back to plaintext. Automatic Bcc recipients also need certificates. Scheduled sends and retries use the same already-protected MIME bytes.

## Read and verify

MailX recognizes S/MIME signed and encrypted messages, then verifies the signature or decrypts the message in memory. The security area distinguishes:

- a valid signature from a trusted certificate;
- an intact signature whose certificate is expired or not yet valid;
- an intact signature whose certificate chain is not trusted;
- a certificate whose permitted use or email address does not match;
- an invalid signature, or an unsupported / damaged CMS structure.

For an encrypted message, MailX tries the private keys stored on this device. If none matches, it shows a clear failure and leaves the original message readable. A message that was both signed and encrypted is verified after decryption. Decrypted HTML is sanitized and displayed in a script-free isolated frame; remote images stay removed. Decrypted attachments can be saved from the reading pane.

Decrypted content is never saved to the local database, indexed for search, translated, summarized or sent to an AI provider. Closing the message discards the transient result. The original encrypted message remains cached like any other message.

## Current limits

MailX does not perform online OCSP or CRL revocation checks. A valid, trusted chain therefore does not prove that a certificate has not been revoked. If your organization requires revocation checking or hardware-backed keys, use a client that provides those controls. Certificate renewal and replacement are manual; messages already signed with an expired certificate remain mathematically verifiable but are reported as expired.
