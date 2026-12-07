# Idle fonts

Fonts the Virtual Device's screensaver clock draws (`../clock.slint`). Every face offers all
twelve, in this order in the Font list. All are under the SIL Open Font License 1.1; each
licence file sits next to its font, and About > Licences lists them. Only the weight the clock
uses ships, as a static TTF. DSEG7 Classic draws only digits and the colon, so a face's words
(weekday, date, AM or PM) use Archivo with it.

| File | Font | Licence | Source |
| --- | --- | --- | --- |
| `Archivo-SemiBold.ttf` | Archivo SemiBold (600), the default | SIL OFL 1.1, `OFL.txt` | https://github.com/Omnibus-Type/Archivo |
| `Inter-SemiBold.ttf` | Inter SemiBold (600), static | SIL OFL 1.1, `OFL-Inter.txt` | https://github.com/rsms/inter, release v4.1 (`Inter-4.1.zip`, `extras/ttf/`) |
| `Outfit-Medium.ttf` | Outfit Medium (500) | SIL OFL 1.1, `OFL-Outfit.txt` | https://github.com/Outfitio/Outfit-Fonts, `fonts/ttf/` at commit 9027738 (v1.100) |
| `Oswald-Medium.ttf` | Oswald Medium (500) | SIL OFL 1.1, `OFL-Oswald.txt` | https://github.com/googlefonts/OswaldFont, `fonts/ttf/` at commit 8979526 (v4.103) |
| `BebasNeue-Regular.ttf` | Bebas Neue (400) | SIL OFL 1.1, `OFL-BebasNeue.txt` | https://github.com/google/fonts/tree/main/ofl/bebasneue |
| `BigShouldersDisplay-Bold.ttf` | Big Shoulders Display Bold (700) | SIL OFL 1.1, `OFL-BigShoulders.txt` | https://github.com/xotypeco/big_shoulders, `Big-Shoulders/fonts/ttf/` at commit 8ba99c9 (v2.002) |
| `DMSerifDisplay-Regular.ttf` | DM Serif Display (400) | SIL OFL 1.1, `OFL-DMSerifDisplay.txt` | https://github.com/google/fonts/tree/main/ofl/dmserifdisplay |
| `Fraunces72pt-SemiBold.ttf` | Fraunces 72pt SemiBold (600), static | SIL OFL 1.1, `OFL-Fraunces.txt` | https://github.com/undercasetype/Fraunces, `fonts/ttf/` at commit 7ccdec3 (v1.003) |
| `SpaceMono-Regular.ttf` | Space Mono (400) | SIL OFL 1.1, `OFL-SpaceMono.txt` | https://github.com/google/fonts/tree/main/ofl/spacemono |
| `JetBrainsMono-Medium.ttf` | JetBrains Mono Medium (500) | SIL OFL 1.1, `OFL-JetBrainsMono.txt` | https://github.com/JetBrains/JetBrainsMono, `fonts/ttf/` at commit 1937130 (v2.305) |
| `Orbitron-SemiBold.ttf` | Orbitron SemiBold (600), static | SIL OFL 1.1, `OFL-Orbitron.txt` | https://github.com/googlefonts/orbitron-vf, `fonts/ttf/` at commit f164828 (v2.001) |
| `DSEG7Classic-Bold.ttf` | DSEG7 Classic Bold (700) | SIL OFL 1.1, `OFL-DSEG.txt` | https://github.com/keshikan/DSEG (release v0.46) |

Inter and Fraunces are variable fonts upstream; the files here are the static instances their
projects publish. Orbitron's original repository (https://github.com/theleagueof/orbitron)
has no 600 weight, so the file comes from the variable remaster Google Fonts builds from.
Fraunces' family name is "Fraunces 72pt" (its optical size for display text).
