import { ROM_PET_CATALOG, ROM_PET_IDS } from "~/components/pets/romPetCatalog";
import { RomPetSprite } from "~/components/pets/RomPetSprite";
import {
  ROM_PET_MODES,
  romLocalSettingsStore,
  useRomLocalSettings,
  type RomLocalSettingsStore,
  type RomPetMode,
} from "~/state/romLocalSettings";

/**
 * Settings surface for composer pets: a three-way mode switch plus a preview
 * grid of every original provider sprite. Preferences persist on this device
 * only, under `rom.petMode`.
 */

export const ROM_PET_MODE_COPY: Readonly<
  Record<RomPetMode, { readonly label: string; readonly description: string }>
> = {
  off: {
    label: "Off",
    description: "No companions on the composer.",
  },
  calm: {
    label: "Calm",
    description: "Static sprites; pose changes land instantly.",
  },
  lively: {
    label: "Lively",
    description: "Sprites glide between poses. Skipped under reduced motion.",
  },
};

const PREVIEW_POSE = "sit" as const;

export interface RomPetSettingsSectionProps {
  readonly store?: RomLocalSettingsStore;
  readonly onPetModeChange?: (mode: RomPetMode) => void;
  readonly className?: string;
}

export function RomPetSettingsSection({
  store,
  onPetModeChange,
  className,
}: RomPetSettingsSectionProps) {
  const activeStore = store ?? romLocalSettingsStore();
  const settings = useRomLocalSettings(activeStore);

  const select = (mode: RomPetMode) => {
    activeStore.getState().setPetMode(mode);
    if (onPetModeChange) onPetModeChange(mode);
  };

  return (
    <section className={`flex flex-col gap-3 ${className ?? ""}`}>
      <div className="flex flex-col gap-1">
        <h2 className="text-foreground text-sm font-semibold">Composer pets</h2>
        <p className="text-muted-foreground text-xs">
          Thirteen original Romulus companions perch on the composer border. The active provider
          leads, subagent providers line up beside it, and Lupa joins whenever two providers are
          working.
        </p>
      </div>

      <div role="radiogroup" aria-label="Composer pet mode" className="flex flex-wrap gap-1.5">
        {ROM_PET_MODES.map((mode) => {
          const copy = ROM_PET_MODE_COPY[mode];
          const selected = settings.petMode === mode;
          return (
            <button
              key={mode}
              type="button"
              role="radio"
              aria-checked={selected}
              data-rom-pet-mode-option={mode}
              onClick={() => select(mode)}
              className={
                selected
                  ? "border-primary bg-primary/10 text-foreground rounded-md border px-2.5 py-1.5 text-left text-xs"
                  : "border-border text-muted-foreground hover:text-foreground rounded-md border px-2.5 py-1.5 text-left text-xs"
              }
            >
              <span className="block font-semibold">{copy.label}</span>
              <span className="text-muted-foreground block text-[11px]">{copy.description}</span>
            </button>
          );
        })}
      </div>

      <div
        data-rom-pet-preview-grid=""
        className="grid grid-cols-2 gap-2 sm:grid-cols-3 lg:grid-cols-4"
      >
        {ROM_PET_IDS.map((petId) => {
          const definition = ROM_PET_CATALOG[petId];
          return (
            <figure
              key={petId}
              data-rom-pet-preview={petId}
              className="border-border bg-card flex items-start gap-2 rounded-md border p-2"
            >
              <RomPetSprite petId={petId} pose={PREVIEW_POSE} cellSize={3} className="shrink-0" />
              <figcaption className="min-w-0">
                <span className="text-card-foreground block text-xs font-semibold">
                  {definition.name}
                </span>
                <span className="text-muted-foreground block truncate text-[11px]">
                  {definition.providerLabel}
                </span>
              </figcaption>
            </figure>
          );
        })}
      </div>
    </section>
  );
}
