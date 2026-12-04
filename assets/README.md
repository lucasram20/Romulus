# Romulus Brand Assets

All platform icons in `assets/{prod,dev,nightly}/`, `apps/web/public/`, and `apps/mobile/assets/`
are generated deterministically from `assets/logos/romulus-mark.png` (and saved to `assets/logos/romulus-logo.png`) via:

```sh
python scripts/generate-romulus-icons.py
```
