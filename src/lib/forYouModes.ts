import { Compass, Heart, History, Sparkles } from "lucide-react";
import type { ComponentType } from "react";

import type { ForYouMode } from "./types";

export interface ForYouModeMeta {
  id: ForYouMode;
  label: string;
  description: string;
  icon: ComponentType<{ size?: number }>;
}

export const FOR_YOU_MODES: ForYouModeMeta[] = [
  {
    id: "forYou",
    label: "For You",
    description:
      "Balanced mix tuned to your rotation, producers, and time of day.",
    icon: Sparkles,
  },
  {
    id: "familiar",
    label: "Familiar",
    description:
      "Comfort picks, top artists, starred tracks, and tight neighbors.",
    icon: Heart,
  },
  {
    id: "discovery",
    label: "Discovery",
    description:
      "Unheard tracks, deep cuts, and wider exploration across your library.",
    icon: Compass,
  },
  {
    id: "rediscover",
    label: "Rediscover",
    description:
      "Favorites you loved before but haven't spun in a while.",
    icon: History,
  },
];
