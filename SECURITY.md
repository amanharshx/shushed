# Security

Shushed hears what other apps play. If you find a way to misuse that, or any other security problem, please report it privately:

1. Go to the [Security tab](https://github.com/amanharshx/shushed/security) of this repository.
2. Press **Report a vulnerability** and describe what you found.

Please do not open a public issue for it. You will hear back within 72 hours, and a fix comes as soon as possible. Only the latest version gets fixes.

## How releases are signed

From version 0.6.1 on, releases are signed with a certificate that was made for Shushed. It does not come from Apple. macOS uses it to see that an update is still Shushed. So it asks for the audio permission once, and not after every update. The update to 0.6.1 itself asks one last time.

The key of this certificate is on GitHub, where only the release job for a version tag uses it. There is also a spare certificate, in case that key is lost. Its key is on the developer's Mac.

If someone stole one of the two keys, a program of theirs that already runs on your Mac could record what your Mac plays. If you have allowed Shushed, macOS would not ask you. Nobody can revoke these certificates. The next version would be signed with a new one, and this page would say so. Until you have that version, you can take the permission away from Shushed with this command:

```bash
tccutil reset AudioCapture com.amanharshx.shushed
```

Do not allow Shushed again before you have the new version.

This command checks that the app on your Mac was signed with one of the two certificates:

```bash
codesign --verify --strict -R='identifier "com.amanharshx.shushed" and (certificate leaf = H"6e0d436cb1424b017c9d5a279f15a65861e480f5" or certificate leaf = H"5501388f2a1a4a3bc1e88cbd484839614b1db7b2")' /Applications/Shushed.app && echo "This is Shushed."
```
