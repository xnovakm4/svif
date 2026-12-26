# Security

Svif opens files that may come from anybody, so a file that crashes it, uses all memory or runs code is a security
problem.

Please report it privately with **Report a vulnerability** on the
[Security page](https://github.com/xnovakm4/svif/security/advisories/new), not in a public issue. A file that shows the
problem helps the most. Only the latest release gets fixes.

Videos are read by libraries of FFmpeg that Svif builds itself, with only the formats listed in `scripts/ffmpeg.sh`, no
network and no programs. A new version of FFmpeg that fixes a security problem is a reason for a release.

Svif asks GitHub for new versions over HTTPS, once a day unless it is turned off. Updates are downloaded from GitHub
Releases only after you agree, and versions after 0.6.2 install only an update that is signed with the same certificate as
all releases. The certificate is not from Apple and the application is not notarized, so macOS cannot tell who made it when
you download it for the first time.
