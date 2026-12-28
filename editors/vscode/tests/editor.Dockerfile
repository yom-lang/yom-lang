# P3.24 isolated editor image for the `editor` rbuild profile.
#
# Provisioning is Lead-only: the Lead builds this on the builder
# (for example:
#   docker build -f editors/vscode/tests/editor.Dockerfile \
#     -t rbuild-yom-editor:1 .
# ) from the already-installed rbuild-desktop:1 base (Node.js,
# Python 3, cargo, and cc present). Agents authoring this file do
# not build it. The default Rust profile and image are untouched.
#
# VS Code stable is installed only from Microsoft's signed APT
# repository. The repository key is pinned to the fingerprint below
# and trusted only for that repository via Signed-By; no other
# third-party sources are added.
FROM rbuild-desktop:1

ENV DEBIAN_FRONTEND=noninteractive

# Microsoft (Release signing) key for packages.microsoft.com.
# The expected fingerprint is a literal in the RUN step below, not
# a build argument: the build fails unless the downloaded keyring
# contains exactly one primary key and its fingerprint matches
# BC528686B50D79E339D3721CEB3E94ADBE1229CF exactly. All testing of
# the provisioned image happens later via rbuild, so this file
# performs no code/node/python/cargo runtime checks.
RUN set -eux; \
    expected_fingerprint=BC528686B50D79E339D3721CEB3E94ADBE1229CF; \
    apt-get update; \
    apt-get install -y --no-install-recommends \
      ca-certificates \
      curl \
      gnupg \
      wget; \
    install -d -m 0755 /etc/apt/keyrings; \
    wget -qO- https://packages.microsoft.com/keys/microsoft.asc \
      | gpg --batch --dearmor -o /etc/apt/keyrings/packages.microsoft.gpg; \
    chmod 0644 /etc/apt/keyrings/packages.microsoft.gpg; \
    actual_fingerprints="$(gpg --batch --show-keys --with-colons \
        /etc/apt/keyrings/packages.microsoft.gpg \
      | awk -F: '$1=="pub" {inpub=1; next} $1=="sub" {inpub=0; next} inpub && $1=="fpr" {print $10; inpub=0}')"; \
    if [ "$actual_fingerprints" != "$expected_fingerprint" ]; then \
      echo "Refusing to trust Microsoft APT key: primary fingerprint(s) [$actual_fingerprints] != pinned $expected_fingerprint" >&2; \
      exit 1; \
    fi; \
    arch="$(dpkg --print-architecture)"; \
    case "$arch" in \
      amd64|arm64|armhf) ;; \
      *) echo "Unsupported architecture for the VS Code APT repository: $arch" >&2; exit 1 ;; \
    esac; \
    printf 'deb [arch=%s signed-by=/etc/apt/keyrings/packages.microsoft.gpg] https://packages.microsoft.com/repos/code stable main\n' "$arch" \
      > /etc/apt/sources.list.d/vscode.list; \
    apt-get update; \
    apt-get install -y --no-install-recommends \
      code \
      xvfb \
      xauth \
      fonts-dejavu-core \
      fonts-liberation \
      util-linux; \
    rm -rf /var/lib/apt/lists/*
