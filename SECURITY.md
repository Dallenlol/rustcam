# Security

Please do not open a public issue for a security problem. Use [private vulnerability reporting](https://github.com/Dallenlol/rustcam/security/advisories/new).

Say which version you use, what an attacker needs, and how to repeat it. Only the newest release gets fixes.

## Where to look

- **The camera channel.** The app hands pictures to a DLL inside the Windows camera service over a named pipe. The name is a hash of a random secret, and only that camera has the secret.
- **The installer.** One step runs as administrator. It writes to `C:\Program Files\RustCam` and to the registry.
- **The updater.** It downloads the newest release from this repository over HTTPS and compares size and SHA-256 with the values from GitHub. The files are not signed.
