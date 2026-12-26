# Where the Linux GUI is compiled (build.yml): Debian 13.
#
# mitsuami's `gtk-kde` compiles a small C++ library against Qt, which only loads on
# a Qt at least as new as the one it was built with. So Qt here is the oldest that
# has a Kirigami mitsuami supports (6.13): Debian 13's, 6.8. Ubuntu 24.04, the
# runner's system, has only Qt 6.4, older than mitsuami can build with.
#
# Only the compiling happens here. The AppImage is still packaged on the runner,
# whose GTK and glibc are older than Debian 13's: what an AppImage bundles decides
# the oldest system it runs on.
FROM debian:13@sha256:db311a288aef4e4e0a3c2c1de9a948150774c7a16ac449fc117c899faff8902c
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      ca-certificates git build-essential pkg-config \
      libgtk-4-dev libadwaita-1-dev \
      libwayland-dev libxkbcommon-dev libxcb1-dev \
      libx11-dev libxrandr-dev libxi-dev libxcursor-dev \
      libgl1-mesa-dev libegl1-mesa-dev \
      qt6-base-dev qt6-base-private-dev qt6-declarative-dev \
 && rm -rf /var/lib/apt/lists/*
