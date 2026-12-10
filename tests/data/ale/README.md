# 2G ALE test vectors (SPECIFICATION.md 60.10)

Real on-air soundings recorded by the user on 2026-12-08 as 250 kHz baseband
centred on the dial frequency; the USB audio (0 to 3.9 kHz) taken to 8 kHz,
16-bit mono, and cut around the sounding.

| File | Channel | Expected words |
|---|---|---|
| `ale_14109_SL3ZXB_20261208T110430Z.wav` | 14109 kHz (amateur HFN) | `TWAS SL3`, `DATA ZXB` repeated (SL3ZXB, from about 4.6 s) |
| `ale_11226_PLA_20261208T111909Z.wav` | 11226 kHz (USAF HFGCS) | `TWAS PLA` repeated (HFGCS Lajes, from about 3.7 s) |

Every word of both decodes with unanimous votes and no Golay correction.
