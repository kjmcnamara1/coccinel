# AUR packaging for Fret

This directory holds the PKGBUILD templates published to the Arch User Repository:

| Package | Directory | Source | Workflow |
| --- | --- | --- | --- |
| `fret` | `packaging/aur/fret/` | Tagged GitHub release tarball (built from source) | `.github/workflows/aur-fret.yml` |
| `fret-bin` | `packaging/aur/fret-bin/` | Prebuilt Linux AppImage from GitHub Releases | `.github/workflows/aur-fret-bin.yml` |
| `fret-git` | `packaging/aur/fret-git/` | Latest `main` branch (built from source) | `.github/workflows/aur-fret-git.yml` |

## Required GitHub Actions secrets

Configure these under **Settings → Secrets and variables → Actions** on `kjmcnamara1/fret`:

1. `AUR_USERNAME` — your AUR account username
2. `AUR_EMAIL` — commit email registered with your AUR account
3. `AUR_SSH_PRIVATE_KEY` — private SSH key matching a public key registered on [aur.archlinux.org](https://aur.archlinux.org)

## First-time setup

Each AUR package repository is created automatically on first push once your SSH key is registered:

- `ssh://aur@aur.archlinux.org/fret.git`
- `ssh://aur@aur.archlinux.org/fret-bin.git`
- `ssh://aur@aur.archlinux.org/fret-git.git`

After adding the secrets above, run the **AUR: Publish fret-git** workflow manually once (`workflow_dispatch`) to seed `fret-git`. `fret` and `fret-bin` publish automatically when a GitHub Release tagged `v<version>` is published (and can also be triggered via `workflow_dispatch`).

`fret-bin` expects release assets named:

- `fret-<version>-Linux-x86_64.AppImage`
- `fret-<version>-Linux-aarch64.AppImage` (optional; skipped automatically if absent)
