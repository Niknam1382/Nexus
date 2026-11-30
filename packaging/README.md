# Packaging

| File | Used by |
| --- | --- |
| `nexus.service` | systemd **user** unit (Linux) |
| `winsw/nexus-service.xml` | WinSW service wrapper (Windows) |

Installers themselves are produced by Tauri in CI
(`.github/workflows/build.yml`): `.msi` on Windows, `.AppImage` + `.deb` on Linux.
The `nexus` backend binary is staged into `apps/desktop/src-tauri/binaries/`
before `tauri build` so the installer is self-contained; the desktop shell looks
for it in the resource directory first.

`llama-server` is deliberately **not** bundled: it is licensed separately, must
match the user's GPU backend (CUDA/Vulkan/Metal/CPU), and ships its own shared
libraries. Nexus resolves it from `NEXUS_LLAMA_SERVER`, the managed cache, or
`PATH` — see `docs/INSTALL.md`.

## systemd

```bash
cp nexus.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now nexus.service
```

## WinSW

1. Download `WinSW-x64.exe`, place it next to `nexus.exe`, rename it
   `nexus-service.exe`.
2. Rename `winsw/nexus-service.xml` to `nexus-service.exe.xml` in that folder.
3. `nexus-service.exe install` then `nexus-service.exe start`.

Install as the logged-in user: a LocalSystem service generally cannot access the
GPU on laptops, and it would read a different models cache.
