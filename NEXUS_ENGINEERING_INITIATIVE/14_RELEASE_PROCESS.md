# 14 — Release Process

**Nexus Engineering Initiative — Release Process**
Date: 2026-12-05
Auditor: Autonomous principal architect (this agent)

## Current release process

### Versioning

Nexus uses semantic versioning (semver). The current version is **0.1.0** (pre-release).

### Release workflow

The release workflow (`.github/workflows/release.yml`) is triggered by:
- Pushing a tag matching `v*` (e.g., `v0.1.0`)

### Release steps

1. **Tag creation**: Create an annotated tag `v0.1.0` with a changelog message
2. **Workflow trigger**: Push the tag to trigger the release workflow
3. **Draft release**: The workflow creates a draft GitHub release
4. **Asset upload**: Build artifacts (installers) are uploaded to the release
5. **Publication**: The release is published (manually or automatically)

### Current release artifacts

| Artifact | Platform | Size |
|----------|----------|------|
| `Nexus_0.1.0_x64_en-US.msi` | Windows | 4.68 MiB |
| `Nexus_0.1.0_x64-setup.exe` | Windows | 3.41 MiB |
| `Nexus_0.1.0_x86_64.AppImage` | Linux | (varies) |
| `nexus_0.1.0_amd64.deb` | Linux | (varies) |

### Build workflow

The build workflow (`.github/workflows/build.yml`) builds installers:
- **Windows**: .msi (via WIX Toolset) + .exe (via NSIS or similar)
- **Linux**: .AppImage + .deb

Builds are triggered by pushes to main (or manually).

## Release workflow issues

### Release workflow #1 (v0.1.0 tag)

The release workflow was triggered by the v0.1.0 tag but **failed**. The failure needs investigation.

**Status**: ❌ Failed

**Impact**: The v0.1.0 release was not created. The tag exists but no release artifacts.

### Build workflow successes

The build workflow has succeeded multiple times:
- Build #17: ✅ Success
- Build #18: ✅ Success
- Build #19: ✅ Success (produced installers)

**Status**: ✅ Builds are working

## Release process gaps

| Gap | Priority | Notes |
|-----|----------|-------|
| Release workflow failure | High | v0.1.0 release failed. Needs fix. |
| Changelog automation | Medium | Manual changelog creation |
| Release notes | Medium | Manual release notes |
| Release signing | Low | Not implemented |
| Pre-release validation | Medium | No automated pre-release checks |

## Recommended release process

### For v0.1.0 (immediate)

1. Fix the release workflow (#1 failure)
2. Re-tag or re-trigger the release
3. Verify the release is created with artifacts
4. Publish the release

### For future releases

1. **Pre-release checklist**:
   - [ ] CI passing (all jobs green)
   - [ ] Installers building successfully
   - [ ] Documentation updated
   - [ ] Changelog drafted

2. **Tag creation**:
   ```bash
   git tag -a v0.1.0 -m "Release v0.1.0: <summary>"
   git push origin v0.1.0
   ```

3. **Verification**:
   - [ ] Release workflow triggered
   - [ ] Draft release created
   - [ ] Artifacts uploaded
   - [ ] Release published

4. **Post-release**:
   - [ ] Verify installation on target platforms
   - [ ] Announce release (if applicable)

## Assessment

**Release status: BLOCKED**

The release workflow fails on v0.1.0 tag. The build workflow succeeds. The immediate priority is to fix the release workflow and complete the v0.1.0 release.

Once the release workflow is fixed, the process is straightforward:
1. Create tag → 2. Workflow triggers → 3. Draft release → 4. Artifacts upload → 5. Publish

This is a simple, well-defined process suitable for a v0.1.0 pre-release.
