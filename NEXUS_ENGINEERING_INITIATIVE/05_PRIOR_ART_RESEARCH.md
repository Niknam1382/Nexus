# 05 — Prior Art Research

**Nexus Engineering Initiative — Prior Art Research**
Generated: 2026-12-05

## Scope

This document surveys existing open-source and commercial projects that overlap with Nexus's capabilities, identifying techniques, architectures, and features that Nexus can learn from or differentiate against.

## Local LLM Inference Platforms

### llama.cpp / llama-server

**What it is**: The reference C++ implementation for running LLaMA and other GGUF models on consumer hardware. Includes `llama-server` — an HTTP server with OpenAI-compatible API.

**Relevant techniques**:
- GGUF format for efficient model storage
- Mixed GPU/CPU execution with layer offloading
- KV cache management
- Multiple quantization formats (F16, Q8_0, Q4_0, Q4_K_M, IQ3_XS, MXFP4, etc.)
- Context size negotiation

**Nexus differentiation**: Nexus adds hardware-aware planning, session persistence, multi-model catalog, and a polished UI. llama.cpp is the engine; Nexus is the platform.

### oobabooga Text Generation WebUI

**What it is**: A Gradio-based web UI for running various text generation backends (llama.cpp, exllamav2, etc.) with extensions for multimodal, whisper, etc.

**Relevant techniques**:
- Model management with multiple backend support
- Extension system for adding features
- Chat interface with conversation management
- Parameter presets for different use cases

**Nexus differentiation**: Text Gen WebUI is a general-purpose interface; Nexus is optimized for specific MoE models with hardware-aware planning. Nexus has a native desktop app (Tauri) rather than a web UI.

### KoboldAI / KoboldCpp

**What it is**: A lightweight llama.cpp wrapper with a web UI, focused on creative writing and roleplay.

**Relevant techniques**:
- Simple, fast UI for quick interactions
- Context management with bombing/editing
- API server mode for integration with other tools

**Nexus differentiation**: KoboldAI is focused on creative writing; Nexus is a general inference platform with planning, session guard, and enterprise features.

### GPT4All

**What it is**: A platform for running open-source language models locally, with a focus on ease of use and privacy.

**Relevant techniques**:
- Simple download and run flow
- Model discovery and recommendation
- Privacy-focused (all local)

**Nexus differentiation**: GPT4All is simpler; Nexus has deeper hardware optimization, session persistence, and a more sophisticated planning engine.

### LM Studio

**What it is**: A desktop app for discovering, downloading, and running GGUF models locally with a chat interface.

**Relevant techniques**:
- Model discovery with local library
- Simple chat interface
- Model loading with memory management

**Nexus differentiation**: LM Studio is a model runner; Nexus is a platform with API server, session management, hardware detection, and planning.

## Session Management / State Persistence

### OpenAI Assistants API

**What it is**: OpenAI's API for building AI assistant applications with thread-based conversation management.

**Relevant techniques**:
- Thread-based conversation storage
- Message management within threads
- Run management (async execution)
- Tool use and function calling

**Nexus differentiation**: OpenAI Assistants are cloud-based; Nexus sessions are local. Nexus doesn't have function calling yet.

### LangChain / LangGraph

**What it is**: Frameworks for building LLM-powered applications with state management, chains, and agents.

**Relevant techniques**:
- State persistence across interactions
- Chain/agent architectures
- Memory modules (conversation buffer, summary, etc.)

**Nexus differentiation**: LangChain is a developer framework; Nexus is an end-user platform. But Nexus's session guard is similar to LangChain's conversation buffer memory.

### SillyTavern / TavernAI

**What it is**: A web-based frontend for connecting to multiple LLM backends, with extensive character/roleplay features.

**Relevant techniques**:
- Multi-backend support (local + API)
- Character memory and persona management
- Extensive chat formatting options
- Extension system

**Nexus differentiation**: SillyTavern is roleplay-focused; Nexus is a general platform. Both support local models, but Nexus has hardware-aware planning.

## Hardware Optimization

### ExLlamaV2

**What it is**: A high-performance CUDA kernel library for running Llama models with GPTQ weights, optimized for RTX cards.

**Relevant techniques**:
- Custom CUDA kernels for faster inference
- Smart memory management for VRAM
- Optimized for specific GPU architectures

**Nexus differentiation**: ExLlamaV2 optimizes for GPTQ weights on specific GPUs; Nexus optimizes the broader system (model selection, placement, session management). Nexus uses llama.cpp which has its own optimizations.

### MLX (Apple)

**What it is**: Apple's framework for running ML models on Apple Silicon, optimized for the unified memory architecture.

**Relevant techniques**:
- Unified memory utilization
- Efficient inference on Apple Silicon
- Model quantization for Apple hardware

**Nexus differentiation**: MLX is Apple-specific; Nexus is cross-platform. If Nexus expands to macOS, MLX-inspired techniques could be valuable.

## Desktop App Patterns

### Rust + Tauri

**What it is**: Tauri is a framework for building small, fast desktop apps with Rust backends and web frontends.

**Relevant techniques**:
- Rust backend for system access
- Web frontend (React, Vue, Svelte, etc.)
- Native OS integration (file system, notifications, etc.)
- Small binary size compared to Electron

**Nexus usage**: Nexus uses Tauri for the desktop shell. This is a well-established pattern.

### Obsidian

**What it is**: A markdown-based knowledge base with local-first storage, plugins, and a polished UI.

**Relevant techniques**:
- Local-first data storage (markdown files)
- Plugin system
- Cross-platform desktop app (Electron-based)

**Nexus differentiation**: Obsidian is for notes; Nexus is for AI inference. But Obsidian's local-first philosophy aligns with Nexus's principles.

## Key Takeaways for Nexus

### Differentiators to emphasize
1. **Hardware-aware planning**: Unlike most tools that just "run the model", Nexus plans which model fits the hardware
2. **Session Guard**: Persistent chat sessions with replay — unique among local tools
3. **Multi-model catalog**: Curated catalog with verified downloads
4. **T0 reference hardware**: Planning against a defined reference machine

### Techniques to consider adopting
1. **Extension/plugin system**: Like SillyTavern or Obsidian, for future extensibility
2. **Preset management**: Like Text Gen WebUI, for different use cases
3. **Multi-backend support**: Eventually support backends beyond llama.cpp
4. **Better context management**: Like KoboldAI's context bombing/editing

### Areas where Nexus is behind
1. **Multimodal support**: Most platforms support image input; Nexus doesn't yet
2. **Function calling**: OpenAI-compatible function calling not implemented
3. **Voice/Speech**: No TTS or STT integration
4. **Extension ecosystem**: No plugin system yet
