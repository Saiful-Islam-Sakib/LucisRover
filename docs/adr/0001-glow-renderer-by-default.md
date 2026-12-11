# 0001. glow (OpenGL) renderer by default, wgpu optional

Status: accepted

## Context
With wgpu on Direct3D 12 the GPU driver alone committed about 290 MB of private memory; the
glow renderer runs at about 40 MB. One Intel Vulkan driver crashed during wgpu device creation.
GitHub-hosted Windows runners have no OpenGL 2+ driver.

## Decision
eframe uses glow by default. `LUCIS_ROVER_RENDERER=wgpu` selects wgpu, forced to DX12 with the
low-power adapter. UI smoke tests in CI use wgpu (DirectX WARP).

## Consequences
Low idle memory for users. Both renderers stay compiled and must keep working; screenshots are
captured by the app itself (`snapshot.rs`) because PrintWindow cannot capture OpenGL surfaces.