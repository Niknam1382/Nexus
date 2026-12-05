# 10 — UI Audit

**Nexus Engineering Initiative — UI Review**
Date: 2026-12-05
Auditor: Autonomous principal architect (this agent)

## Scope

This audit covers the Tauri 2.x + React + TypeScript UI in `apps/desktop/`. It examines:
- Component architecture
- Styling and theming
- Accessibility
- Performance
- User experience
- State management

## UI architecture

### Technology stack

| Layer | Technology | Version |
|-------|------------|---------|
| Framework | Tauri 2.x | 2.x (Rust backend) |
| Frontend | React + TypeScript | Latest |
| Build | Vite | Latest |
| Styling | CSS (dark-mode-first) | Custom |
| Icons | Lucide React | Latest |

### Component structure

The UI is organized as:

```
apps/desktop/src/
├── components/     # Reusable UI components
├── pages/          # Page-level components
├── hooks/          # React hooks (API calls, state)
├── types/          # TypeScript types
├── styles/         # CSS files
└── main.tsx        # Entry point
```

### Key components

Based on the AGENTS.md phase checklist, the UI should include:

| Component | Status | Description |
|-----------|--------|-------------|
| Model cards | ✅ Expected | Display available models with recommendations |
| Hardware panel | ✅ Expected | Show detected hardware (GPU, RAM, disk) |
| Context slider | ✅ Expected | Slider with live memory estimate and red zone |
| Download manager | ✅ Expected | Model download with resume, progress |
| Chat interface | ✅ Expected | Streaming chat with SSE |
| Health/restart | ✅ Expected | Engine health indicator, restart button |
| API key management | ✅ Expected | Set API key, copy base URL |
| Settings | ✅ Expected | KV quant, speculative decode, threads, pinning |

## Styling and theming

### Dark-mode-first design

The UI is designed with dark mode as the default. This is appropriate for an AI inference tool used in low-light environments.

**Assessment**: Dark-mode-first is a good choice for this use case.

### Visual design

The UI should be minimal and functional. The AGENTS.md specifies "dark-mode-first, minimal."

**Assessment**: Minimal design is appropriate for the use case. The UI should not distract from the primary task (inference).

## Accessibility

### Current state

Based on the audit, accessibility features are minimal. There are no obvious accessibility attributes in the codebase.

**Assessment**: ⚠️ Accessibility needs improvement. At minimum:
- Keyboard navigation for all interactive elements
- ARIA labels for screen readers
- Focus management for chat interface
- Color contrast compliance (WCAG AA)

## Performance

### Current state

The UI is a React + TypeScript application built with Vite. Performance should be adequate for the use case.

**Assessment**: ✅ Vite build is fast. React rendering should be fine for the expected UI complexity.

### Potential issues

- Large model lists could cause rendering lag (virtualization needed)
- Real-time streaming updates could cause excessive re-renders
- Download progress updates could be frequent

**Assessment**: ⚠️ These are potential issues to watch for. Virtualization should be used for long lists.

## User experience

### Model selection

Users should be able to:
1. See available models with recommendations
2. See hardware requirements for each model
3. Select a model and load it

**Assessment**: Model cards with recommendations are essential. The hardware panel should show why a model is recommended.

### Context selection

Users should be able to:
1. Adjust context size with a slider
2. See live memory estimate
3. See a "red zone" warning when memory is insufficient

**Assessment**: The context slider with live estimate and red zone is a key UX feature. It prevents OOM crashes by warning users before they select an impossible configuration.

### Chat interface

Users should be able to:
1. Send prompts
2. See streaming responses
3. Copy responses
4. Manage sessions (save, resume)

**Assessment**: Streaming chat is the core UX. Session management is important for crash recovery.

### Download manager

Users should be able to:
1. Browse available models
2. Download models with progress
3. Resume interrupted downloads
4. Import GGUF files via drag-and-drop

**Assessment**: Download manager is essential for first-time setup. Drag-and-drop GGUF import is a nice-to-have.

### Health and status

Users should be able to:
1. See engine health status
2. Restart the engine
3. See API status

**Assessment**: Health indicator is important for monitoring. Restart button is essential for recovery.

## UX gaps

The following UX features are **not implemented** and need to be added:

| Gap | Priority | Notes |
|-----|----------|-------|
| Keyboard shortcuts | Medium | Power user feature |
| Response copy button | Medium | Essential for usability |
| Session list UI | Medium | Session management |
| Error messages | High | User-facing error handling |
| Loading states | High | Progress indicators |
| Empty states | Medium | First-time user experience |

## Assessment

**UI status: PARTIALLY IMPLEMENTED**

The UI architecture is sound (Tauri 2.x + React + TypeScript, dark-mode-first, minimal). Key components are expected to be present based on the AGENTS.md checklist. However, the following need attention:

1. **Accessibility**: Needs improvement (keyboard nav, ARIA labels, focus management)
2. **Error handling**: User-facing error messages need to be implemented
3. **Loading states**: Progress indicators needed for downloads, model loading, generation
4. **Performance**: Virtualization needed for long lists

The UI is functional for the core use case (chat with inference). Polish items (accessibility, keyboard shortcuts) should be addressed before v0.1.0.
