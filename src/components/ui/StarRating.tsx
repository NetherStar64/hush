import { Star } from "lucide-react";
import { useState } from "react";

import ui from "../../styles/ui.module.css";

const RATINGS = [1, 2, 3, 4, 5] as const;

interface StarRatingProps {
  /** Current rating from 0 (unrated) to 5. */
  value: number;
  /** Called with the new absolute rating; clicking the selected star clears it. */
  onChange: (rating: number) => void;
  /** Label used for screen readers, e.g. "Song rating". */
  label?: string;
  size?: number;
  disabled?: boolean;
  className?: string;
}

export function StarRating({
  value,
  onChange,
  label = "Rating",
  size = 15,
  disabled = false,
  className = "",
}: StarRatingProps) {
  const [hovered, setHovered] = useState<number | null>(null);
  const current = Math.min(5, Math.max(0, Math.round(value) || 0));
  const shown = hovered ?? current;

  return (
    <div
      className={`${ui.stars} ${className}`}
      role="group"
      aria-label={`${label} rating: ${current} of 5`}
      onMouseLeave={() => setHovered(null)}
    >
      {RATINGS.map((rating) => (
        <button
          key={rating}
          type="button"
          className={`${ui.star} ${rating <= current ? ui.starFilled : ""}`}
          data-filled={rating <= shown}
          disabled={disabled}
          aria-label={
            rating === current
              ? `Clear ${label.toLowerCase()} rating (currently ${rating} of 5)`
              : `Rate ${label.toLowerCase()} ${rating} of 5`
          }
          title={
            rating === current
              ? `${rating} of 5 — click to clear`
              : `${rating} of 5`
          }
          onMouseEnter={() => setHovered(rating)}
          onFocus={() => setHovered(rating)}
          onBlur={() => setHovered(null)}
          onClick={(event) => {
            event.preventDefault();
            event.stopPropagation();
            onChange(rating === current ? 0 : rating);
          }}
        >
          <Star
            size={size}
            strokeWidth={1.7}
            fill={rating <= shown ? "currentColor" : "none"}
          />
        </button>
      ))}
    </div>
  );
}
