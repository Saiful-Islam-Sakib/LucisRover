# 0001. Automatic OpenGL / DirectX 12 renderer selection

Status: accepted

## Context
With wgpu on Direct3D 12 the GPU driver alone committed about 290 MB of private memory; the
glow renderer runs at about 40 MB. One Intel Vulkan driver crashed during wgpu device creation.
GitHub-hosted Windows runners have no OpenGL 2+ driver.

## Decision
Automatic mode uses glow by default, but selects wgpu in Windows Sandbox and Remote Desktop,
where OpenGL can create a window without presenting usable content. Settings > Appearance lets
the user explicitly select Automatic, OpenGL or DirectX 12; the choice takes effect after
restart. `LUCIS_ROVER_RENDERER=glow|wgpu` remains a diagnostic and CI override. wgpu is forced
to DX12 with the low-power adapter. UI smoke tests in CI use wgpu (DirectX WARP).

## Consequences
Low idle memory for ordinary desktop users, with transparent compatibility handling in known
virtual/remote environments. Both renderers stay compiled and must keep working; screenshots
are captured by the app itself (`snapshot.rs`) because PrintWindow cannot capture OpenGL
surfaces.