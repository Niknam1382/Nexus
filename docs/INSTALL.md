# Install

Nexus is two pieces:

1. the **backend** (`nexus`) — planner, supervisor, proxy, downloads;
2. **`llama-server`** — the inference engine, which Nexus does *not* bundle.

The desktop installer ships (1) and expects (2) on `PATH` or in
`NEXUS_LLAMA_SERVER`.

## 1. Get llama.cpp

Nexus targets a recent `llama-server` with `-ncmoe`, `--cache-reuse`,
`--draft-max`, `--jinja` and `--direct-io`.

**Windows** — download a release build from
[`ggml-org/llama.cpp` releases](https://github.com/ggml-org/llama.cpp/releases)
(`llama-*-bin-win-cuda-x64.zip` for NVIDIA, `...-vulkan-x64.zip` for AMD/Intel),
then either add the folder to `PATH` or set:

```bat
setx NEXUS_LLAMA_SERVER "C:\tools\llama.cpp\llama-server.exe"
```

**Linux**

```bash
git clone https://github.com/ggml-org/llama.cpp && cd llama.cpp
cmake -B build -DGGML_CUDA=ON -DLLAMA_CURL=ON      # drop GGML_CUDA for CPU/Vulkan
cmake --build build --config Release -j
sudo install -m755 build/bin/llama-server /usr/local/bin/
```

Verify:

```bash
llama-server --version
nexus doctor          # reports "llama-server: /usr/local/bin/llama-server"
```

## 2. Install Nexus

### Windows

Run `Nexus_0.1.0_x64_en-US.msi`. It installs the UI and the `nexus` backend into
`%LOCALAPPDATA%\Nexus` and adds a Start-menu entry.

To run headless instead:

```bat
nexus serve
```

### Linux

```bash
chmod +x Nexus_0.1.0_amd64.AppImage && ./Nexus_0.1.0_amd64.AppImage
# or
sudo dpkg -i nexus_0.1.0_amd64.deb && nexus serve
```

AppImage needs FUSE; on systems without it:
`./Nexus_0.1.0_amd64.AppImage --appimage-extract-and-run`.

## 3. First run

1. Open Nexus. The hardware panel shows the detected tier (T0–T3).
2. The recommended model is preselected (on a 4 GB card: `gpt-oss-20b` MXFP4,
   an 11.3 GiB download, 64K context).
3. Press **Download**. Downloads are ranged and resumable — interrupt it, press
   Download again, it continues from the byte it stopped at.
4. Press **Load model**. First load of a large model takes a while (expert
   prefetch runs before the engine is declared ready).
5. Chat in the window, or point any OpenAI client at
   `http://127.0.0.1:11435/v1`.

Already have a `.gguf`? Drag it onto the window (desktop app) or paste its path in
**Models on disk → Import**. It is indexed in the local manifest and appears in
the model list.

## Where things live

| What | Windows | Linux |
| --- | --- | --- |
| Models | `%APPDATA%\Nexus\models` | `~/.nexus/models` |
| Config | `%APPDATA%\Nexus\config.json` | `~/.nexus/config.json` |
| Sessions (SQLite) | `%APPDATA%\Nexus\sessions.db` | `~/.nexus/sessions.db` |
| Engine log | `%APPDATA%\Nexus\logs\engine.log` | `~/.nexus/logs/engine.log` |

Override the models directory with `NEXUS_MODELS_DIR=/mnt/big/gguf`.

## Configuration

`config.json`, all fields optional (unknown fields are ignored, so an older build
still loads a newer file):

```json
{
  "port": 11435,
  "bind": "127.0.0.1",
  "context": 65536,
  "kv": "q8_0",
  "speculative": false,
  "pinning": "balanced",
  "threads": 0,
  "reserve_os_mb": 3072,
  "vram_reserve_mb": 320,
  "session_messages": 20,
  "prefetch_enabled": true,
  "prefetch_budget_mb": 4096,
  "mmap": true,
  "flash_attention": true
}
```

### Environment variables

| Variable | Effect |
| --- | --- |
| `NEXUS_PORT` | API port (engine uses port + 1) |
| `NEXUS_BIND` | bind address; non-loopback requires `NEXUS_API_KEY` |
| `NEXUS_API_KEY` | require `Authorization: Bearer <key>` |
| `NEXUS_LLAMA_SERVER` | explicit `llama-server` path |
| `NEXUS_MODELS_DIR` | GGUF cache location |
| `NEXUS_HF_TOKEN` | token for gated Hugging Face repos |
| `NEXUS_CONTEXT` | default context |
| `NEXUS_LOG` | `error`/`warn`/`info`/`debug` |
| `NEXUS_NO_BACKEND` | desktop shell does not spawn the backend (managed separately) |

## Run as a service

**Linux (systemd, user unit):**

```bash
mkdir -p ~/.config/systemd/user
cp packaging/nexus.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now nexus.service
journalctl --user -u nexus -f
```

`Restart=on-failure`, `RestartSec=2` — the inner supervisor handles engine
crashes; systemd is the outer net for the orchestrator itself.

**Windows (WinSW):** see `packaging/winsw/nexus-service.xml` for the install
steps. Run the service as the logged-in user, not LocalSystem: a LocalSystem
service usually cannot see the GPU on laptops.

## Troubleshooting

| Symptom | Cause and fix |
| --- | --- |
| `llama-server: NOT FOUND` | set `NEXUS_LLAMA_SERVER` or add it to `PATH` |
| Engine stuck in `restarting` | read **Engine log** in the UI; usually a missing/mismatched GGUF or too little RAM. The planner already stepped the context down once |
| `engine_unavailable` from the API | engine is loading or crashed; retry — the supervisor relaunches it |
| 128K selection drops to 64K | intended: the ladder refuses a plan that would OOM. Lower the quantization or the context |
| Very slow with a 120B model | the model volume is not an SSD, or RAM is below the streaming working set; `nexus doctor` reports the disk class it measured |
| AMD/Intel iGPU reports tiny VRAM | shared memory is capped on purpose; the planner will not trust a number the driver cannot keep |
| UI shows "backend is not reachable" | nothing is listening on 11435: run `nexus serve` |

## Uninstall

Windows: Apps → Nexus → Uninstall. Linux: `apt remove nexus` (or delete the
AppImage). Models are not deleted automatically; remove the models directory when
you want the disk back.
