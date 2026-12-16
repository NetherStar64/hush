import { Star } from "lucide-react";
import { useRef, useState, type KeyboardEvent } from "react";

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
  const buttonsRef = useRef<Array<HTMLButtonElement | null>>([]);
  const current = Math.min(5, Math.max(0, Math.round(value) || 0));
  const shown = hovered ?? current;
  // Roving tab stop so the group costs one Tab press instead of five.
  const tabStop = current === 0 ? 1 : current;

  const focusStar = (index: number) => {
    const target = buttonsRef.current[index];
    if (!target) return;
    target.focus();
    setHovered(RATINGS[index]);
  };

  const handleStep = (
    event: KeyboardEvent<HTMLButtonElement>,
    index: number,
  ) => {
    switch (event.key) {
      case "ArrowRight":
      case "ArrowUp":
        event.preventDefault();
        focusStar((index + 1) % RATINGS.length);
        break;
      case "ArrowLeft":
      case "ArrowDown":
        event.preventDefault();
        focusStar((index - 1 + RATINGS.length) % RATINGS.length);
        break;
      case "Home":
        event.preventDefault();
        focusStar(0);
        break;
      case "End":
        event.preventDefault();
        focusStar(RATINGS.length - 1);
        break;
    }
  };

  return (
    <div
      className={`${ui.stars} ${className}`}
      role="radiogroup"
      aria-label={`${label} rating: ${current} of 5`}
      onMouseLeave={() => {
        setHovered(null);
      }}
      onBlur={(event) => {
        // Only clear the preview once focus leaves the whole group.
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
          setHovered(null);
        }
      }}
    >
      {RATINGS.map((rating, index) => {
        const checked = rating === current;
        return (
          <button
            key={rating}
            ref={(element) => {
              buttonsRef.current[index] = element;
            }}
            type="button"
            role="radio"
            aria-checked={checked}
            tabIndex={rating === tabStop ? 0 : -1}
            className={`${ui.star} ${rating <= current ? ui.starFilled : ""}`}
            data-filled={rating <= shown}
            disabled={disabled}
            aria-label={
              checked
                ? `${label} rating ${rating} of 5, activate to clear`
                : `Rate ${label.toLowerCase()} ${rating} of 5`
            }
            title={
              checked ? `${rating} of 5 — click to clear` : `${rating} of 5`
            }
            onMouseEnter={() => setHovered(rating)}
            onFocus={() => setHovered(rating)}
            onKeyDown={(event) => handleStep(event, index)}
            onClick={(event) => {
              event.preventDefault();
              event.stopPropagation();
              onChange(checked ? 0 : rating);
            }}
          >
            <Star
              size={size}
              strokeWidth={1.7}
              fill={rating <= shown ? "currentColor" : "none"}
            />
          </button>
        );
      })}
    </div>
  );
}
