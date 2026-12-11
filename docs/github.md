# GitHub setup

1. Push this repository to a **public** GitHub repository with default branch `main`.
2. Enable Actions and choose **GitHub Actions** as the Pages source.
3. Configure the `github-pages` environment to allow deployment from version tags
   such as `v*`; its default branch restrictions may otherwise reject tag builds.
4. Generate a persistent EC signing key outside this repository (P-256 or P-384):

   Keep the key in a directory of its own (`$HOME/.config/uflinux` is the desktop's
   user-preference directory):

   ```sh
   install -d -m 700 "$HOME/.config/uflinux3-signing"
   openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 \
     -out "$HOME/.config/uflinux3-signing/uflinux.ec"
   chmod 600 "$HOME/.config/uflinux3-signing/uflinux.ec"
   openssl pkey -in "$HOME/.config/uflinux3-signing/uflinux.ec" -pubout \
     -out "$HOME/.config/uflinux3-signing/uflinux.ec.pub"
   ```

5. Add two Actions secrets containing the **PEM file contents**, not paths or
   base64: `APK_SIGNING_PRIVATE_KEY` and `APK_SIGNING_PUBLIC_KEY`.
6. For the distribution repository, set the custom Pages domain
   `repo.uflinux.org` (DNS `CNAME` record `repo` → the `github.io` site) in
   Settings → Pages; builds then use `https://repo.uflinux.org/apk/v3.25/uflinux`
   by default. Otherwise the workflow derives
   `https://OWNER.github.io/REPO/apk/v3.25/uflinux` (and handles account-site repos).
   Repository variable `APK_REPOSITORY_URL` overrides both. The kernel repository's
   site needs the same treatment on its own repository: a `CNAME` record `kernel` →
   the same `github.io` target, and `kernel.uflinux.org` as that repository's Pages
   custom domain. `site.yml` writes the domain into the artifact it deploys, so the
   setting travels with the repository rather than living only in the web interface.
7. Run the workflow manually to inspect development artifacts. Then tag a release:

   ```sh
   git tag v0.1.0
   git push origin v0.1.0
   ```

Pull requests and main pushes build x86_64; manual runs and version tags use all
four architectures.
Device disk images are built for version tags and for manual runs where the
**Build device images** option is enabled. They are supplementary: an experimental
board target may fail without failing the release, and the images are uploaded to
the release only after it has been published, so a device problem cannot leave a
release half published. See [device images](device-images.md).
Only push events for valid version tags can publish. Manual runs never become
release builds by supplying a private key. Protect the default branch and release
tags according to the maintainer access you intend to grant.

Compilation uses one independent job per package-origin published for the
architecture, so nine per architecture plus a tenth for `uflinux-nvidia` on
x86_64, with separate caches and development keys and a maximum of eight
concurrent jobs. Each job
first tries to reuse the origin's published packages, and only compiles when the
repository has nothing matching to offer, so an unchanged origin costs a download
instead of a build (see
[published package reuse](building.md#published-package-reuse)). Every job still
uploads a shard.
The image job checks completeness, build identity, archive hashes and native
reproducibility reports before signing. It downloads compile artifacts directly
to avoid an extra upload/download of the combined package and cache archives. Release input assets retain
origin-specific cache archives. Images and VM tests remain separate matrix jobs.
Compilation is interrupted
before the six-hour job limit so caches can be saved. Emulated cold builds can be
slow: an incomplete architecture fails the release instead of silently disappearing
from the matrix. Rerun failed jobs after examining their logs.

Release keys are passed only to signing/assembly and repository-index steps.
Private key files are removed when those commands finish, including failures.
Builds use isolated development keys without release secrets. Only public keys,
APKs, images, caches of public inputs, and test/build records are uploaded.

Publication is serialized. It requires package/desktop verification for every
architecture and actual ISO installation/reboot reports for every configured
firmware mode. It first prepares a draft release, deploys the complete signed
Pages repository, and publishes the draft after deployment succeeds. If deployment
fails, the release remains a draft and can be retried. A fresh client verifies the
signed Pages layout before deployment, including a defaults-package upgrade from
the oldest retained release when one exists. After deployment, the same checks
run against the public HTTPS repository before the draft becomes public. The
first release records that no earlier version exists. The initial public key
is pinned to the verified image key, rather than trusted from the network alone.
Pages and Releases are
separate services; this is not a cross-service atomic transaction.

GitHub Releases contains ISOs, compressed device images and their checksums.
Rebuild inputs remain available as workflow artifacts under the configured retention
period; package inventories and test records remain in the image and VM artifacts.

The kernel packages come from the [UFlinux kernel releases](https://github.com/UFlinux-project/kernel/releases).
No release tag is pinned: a build uses the newest release at the moment it resolves
one, and checks every asset against the SHA-256 digest GitHub publishes with it.
`config/kernels.json` holds what that release has to provide — the repository,
the kernel signing key hash, and the required package target per architecture — so a
newest release that stops carrying one of them fails the build instead of silently
dropping a board. Each target is published as two packages, the kernel and its
modules, and a release missing either half is refused for the same reason.
`scripts/kernel-release.py` prints the release that would be used;
the workflow resolves it once and hands the tag to every later job through
`UFLINUX_KERNEL_TAG`, so a kernel published mid-run cannot give the ISO and the
repository different packages. Set that variable to build against one release
explicitly.
For publication, the kernel repository's own `site.yml` converts the outer
compression to Deflate for Alpine's stock apk-tools. The release packages are built
unprivileged, so every path they carry is owned by `nobody`, and apk treats an owner
it cannot restore as a broken package — which aborts an installation whose `/boot` is
the vfat ESP. That publication therefore rewrites that one owner name to `root` in the
package descriptor and re-signs the package with the release key, since the rewrite
drops the release signature. The signed contents are otherwise preserved. Each flavour
is published as a kernel package and a modules package that the kernel pins by exact
version, and both are converted, so the conversion, ownership rewrite and re-signing
are applied to each of them.
The site indexes them as `<series>/<arch>/Packages.adb` and names the release it
serves in `release.txt` beside the release's public key, so one line serves every
architecture: `v3 https://kernel.uflinux.org/v3.25` in `/etc/apk/repositories`. The
`uflinux` package installs that line and the key, so a new installation upgrades its
kernel with apk without any configuration. An existing installation can add the same
line and import the published `uflinux-kernel.ec.pem.pub` to use it.
Builds instead stage the kernel packages they need, because a build pins a release
while the site always serves the newest one. The published repository carries a
`kernels.json` naming the tag and asset hashes it was built against; the
post-deployment check re-reads that release and refuses the generation if the assets
differ. It then follows the kernel line a shipped system reads: the site's key has to
be the bundled one, and every package its index advertises has to fetch and verify
through it. The report names both the release this one was built against and the
release the site serves, so a site that stopped following the kernel repository is
visible without costing a release.

The repository keeps the current generation and two previous generations of
custom APKs. The next publication retrieves its history from the existing Pages repository.
Upstream packages and ISOs are not hosted on Pages. Publishing refuses a Pages
payload over 900 MiB and an individual release asset at or above 2 GiB, naming the
offending file. An ISO at or above 1900 MiB is annotated as a warning instead, so a
release fails on a size that was already visible in the previous run. Each image
record also stores the ISO's exact length as `iso_bytes`.

Input archives and multiarchitecture compiler caches consume significant artifact
storage. Review your account's storage usage and retention settings. Per-run
compiler cache keys allow saving progress after a failed or interrupted build.

To verify downloads:

```sh
sha256sum -c SHA256SUMS
gh attestation verify uflinux-0.1.0-x86_64.iso --repo OWNER/REPO
gh attestation verify uflinux-0.1.0-rpi-aarch64.img.zst --repo OWNER/REPO
```

Device images are not listed in `SHA256SUMS`; each has its own `.img.zst.sha256`
sidecar next to it.

Download the ISOs named in SHA256SUMS before checking it. The Pages repository
provides `uflinux.ec.pub`; install it under the same name in `/etc/apk/keys` when
manually configuring a client. The apps repository is signed by a separate key,
`uflinux3.ec384.pub`, which `uflinux-release` installs and which is also published
next to the apps index. Verify the initial key through an independently trusted
channel, rather than treating a checksum downloaded beside a file as independent
authentication.
