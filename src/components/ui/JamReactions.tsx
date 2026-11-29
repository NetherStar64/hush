import { Plus, Search, SmilePlus } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import type { CSSProperties } from "react";

import { useSession } from "../../store/session";
import styles from "../../styles/jam-reactions.module.css";

export const JAM_EMOJIS = ["🔥", "❤️", "🙌", "😮", "😂", "🎵", "👏", "💯"];

interface EmojiEntry {
  e: string;
  k: string;
}

const EMOJI_CATALOG: { group: string; items: EmojiEntry[] }[] = [
  {
    group: "Vibes & Music",
    items: [
      { e: "🔥", k: "fire lit hot banger" },
      { e: "🎵", k: "music note song" },
      { e: "🎶", k: "notes melody music" },
      { e: "🎧", k: "headphones listen" },
      { e: "🎸", k: "guitar rock" },
      { e: "🎹", k: "piano keys synth" },
      { e: "🥁", k: "drums beat" },
      { e: "🎷", k: "sax jazz" },
      { e: "🎺", k: "trumpet brass" },
      { e: "🎤", k: "mic sing karaoke" },
      { e: "🪩", k: "disco ball dance party" },
      { e: "💃", k: "dance salsa groove" },
      { e: "🕺", k: "dance disco groove" },
      { e: "✨", k: "sparkles magic vibes" },
      { e: "🌙", k: "moon night chill" },
      { e: "⚡", k: "lightning energy electric" },
    ],
  },
  {
    group: "Faces",
    items: [
      { e: "😍", k: "love heart eyes" },
      { e: "🥰", k: "adore warm cozy" },
      { e: "😂", k: "laugh lol funny" },
      { e: "🤣", k: "rofl laugh funny" },
      { e: "😭", k: "cry sob emotional sad" },
      { e: "🥹", k: "tears happy touched" },
      { e: "😮", k: "wow surprised omg" },
      { e: "🤯", k: "mind blown shock" },
      { e: "😎", k: "cool sunglasses chill" },
      { e: "🤩", k: "starstruck amazed" },
      { e: "🥳", k: "party celebrate" },
      { e: "🫠", k: "melt vibe" },
      { e: "😴", k: "sleep chill cozy" },
      { e: "😤", k: "hype flex" },
      { e: "😈", k: "devil villain" },
      { e: "💀", k: "skull dead rip" },
      { e: "👻", k: "ghost spooky" },
      { e: "🤡", k: "clown funny" },
      { e: "🥶", k: "cold icy fresh" },
      { e: "🥵", k: "hot fire" },
      { e: "🫡", k: "salute respect" },
      { e: "🫣", k: "peek shy" },
      { e: "🤔", k: "think hmm" },
      { e: "😬", k: "grimace awkward" },
    ],
  },
  {
    group: "Hands & Hearts",
    items: [
      { e: "❤️", k: "heart red love" },
      { e: "🧡", k: "heart orange" },
      { e: "💛", k: "heart yellow" },
      { e: "💚", k: "heart green" },
      { e: "💙", k: "heart blue" },
      { e: "💜", k: "heart purple" },
      { e: "🖤", k: "heart black" },
      { e: "🤍", k: "heart white" },
      { e: "❤️‍🔥", k: "heart fire passion" },
      { e: "💔", k: "broken heart sad" },
      { e: "🙌", k: "hands praise yay" },
      { e: "👏", k: "clap applause bravo" },
      { e: "👍", k: "thumbs up yes good" },
      { e: "👎", k: "thumbs down no" },
      { e: "🤘", k: "rock metal horns" },
      { e: "🤟", k: "love you rock" },
      { e: "✌️", k: "peace chill" },
      { e: "🫶", k: "heart hands love" },
      { e: "🙏", k: "pray please thanks" },
      { e: "🤝", k: "handshake deal" },
      { e: "💪", k: "strong flex gym" },
      { e: "👑", k: "crown king queen dj" },
      { e: "💯", k: "100 perfect" },
      { e: "🎉", k: "party confetti celebrate" },
    ],
  },
  {
    group: "Fun & Nature",
    items: [
      { e: "🚀", k: "rocket launch moon" },
      { e: "🌟", k: "star glow" },
      { e: "🌈", k: "rainbow color" },
      { e: "🌊", k: "wave ocean chill" },
      { e: "🌸", k: "flower blossom spring" },
      { e: "🌻", k: "sunflower summer" },
      { e: "☕", k: "coffee cozy lofi" },
      { e: "🍵", k: "tea matcha cozy" },
      { e: "🍕", k: "pizza food" },
      { e: "🍺", k: "beer drink cheers" },
      { e: "🥂", k: "cheers champagne toast" },
      { e: "🐱", k: "cat meow kitty" },
      { e: "🐶", k: "dog puppy" },
      { e: "🐸", k: "frog pepe" },
      { e: "🦋", k: "butterfly" },
      { e: "🐐", k: "goat greatest" },
    ],
  },
];

const RECENT_KEY = "hush:jam:recent-emojis";

function loadRecent(): string[] {
  try {
    const raw = localStorage.getItem(RECENT_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed)
      ? parsed.filter((x): x is string => typeof x === "string").slice(0, 8)
      : [];
  } catch {
    return [];
  }
}

function saveRecent(emoji: string): string[] {
  const next = [emoji, ...loadRecent().filter((e) => e !== emoji)].slice(0, 8);
  try {
    localStorage.setItem(RECENT_KEY, JSON.stringify(next));
  } catch {
    /* ignore storage errors */
  }
  return next;
}

/** Extract the first emoji/grapheme cluster or short custom emoji string. */
function extractCustomEmoji(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  // Require at least one non-ASCII symbol/emoji character so plain search words
  // like "fire" filter the grid instead of sending literal English text.
  if (/^[\x20-\x7E]+$/.test(trimmed)) return null;
  if (typeof Intl !== "undefined" && "Segmenter" in Intl) {
    const seg = new Intl.Segmenter(undefined, { granularity: "grapheme" });
    const first = seg.segment(trimmed)[Symbol.iterator]().next().value;
    if (first?.segment && [...first.segment].length <= 16) {
      return first.segment;
    }
  }
  const chars = [...trimmed];
  return chars.slice(0, 16).join("");
}

function EmojiPickerBody({
  inline = false,
  onPick,
}: {
  inline?: boolean;
  onPick: (emoji: string) => void;
}) {
  const [query, setQuery] = useState("");
  const [recent, setRecent] = useState<string[]>(() => loadRecent());
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!inline) {
      requestAnimationFrame(() => inputRef.current?.focus());
    }
  }, [inline]);

  const customEmoji = useMemo(() => extractCustomEmoji(query), [query]);

  const fire = (emoji: string) => {
    setRecent(saveRecent(emoji));
    onPick(emoji);
  };

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return EMOJI_CATALOG;
    return EMOJI_CATALOG.map((cat) => ({
      group: cat.group,
      items: cat.items.filter(
        (item) => item.e.includes(q) || item.k.includes(q),
      ),
    })).filter((cat) => cat.items.length > 0);
  }, [query]);

  return (
    <div className={`${styles.picker} ${inline ? styles.pickerInline : ""}`}>
      <div className={styles.searchRow}>
        <Search size={13} />
        <input
          ref={inputRef}
          className={styles.searchInput}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              if (customEmoji) {
                fire(customEmoji);
                setQuery("");
              } else if (filtered[0]?.items[0]) {
                fire(filtered[0].items[0].e);
              }
            }
          }}
          placeholder="Search or paste any emoji (Win+.)…"
          spellCheck={false}
        />
        {customEmoji ? (
          <button
            type="button"
            className={styles.sendCustomBtn}
            onClick={() => {
              fire(customEmoji);
              setQuery("");
            }}
          >
            Send {customEmoji}
          </button>
        ) : null}
      </div>

      <div className={styles.grid}>
        {!query.trim() && recent.length ? (
          <>
            <div className={styles.gridLabel}>Recent</div>
            {recent.map((emoji) => (
              <button
                key={`recent-${emoji}`}
                type="button"
                className={styles.emojiBtn}
                onClick={() => fire(emoji)}
                aria-label={`React with ${emoji}`}
              >
                {emoji}
              </button>
            ))}
          </>
        ) : null}

        {filtered.map((cat) => (
          <div key={cat.group} style={{ display: "contents" }}>
            <div className={styles.gridLabel}>{cat.group}</div>
            {cat.items.map((item) => (
              <button
                key={`${cat.group}-${item.e}`}
                type="button"
                className={styles.emojiBtn}
                onClick={() => fire(item.e)}
                aria-label={`React with ${item.e}`}
              >
                {item.e}
              </button>
            ))}
          </div>
        ))}
      </div>

      {!filtered.length && !customEmoji ? (
        <div className={styles.pickerHint}>
          Paste or type any emoji (Win+. / Ctrl+Cmd+Space) and press Enter
        </div>
      ) : null}
    </div>
  );
}

export function JamReactionsOverlay() {
  const reactions = useSession((state) => state.reactions);

  if (!reactions.length) return null;

  return (
    <div className={styles.overlay} aria-hidden="true">
      {reactions.map((item) => {
        const style = {
          left: `${item.x}%`,
          "--jam-drift": `${item.drift}px`,
          "--jam-tilt": `${item.tilt}deg`,
          "--jam-scale": item.scale,
          "--jam-dur": `${item.durationMs}ms`,
        } as CSSProperties;

        return (
          <div key={item.id} className={styles.particle} style={style}>
            <span className={styles.emoji}>{item.emoji}</span>
            <span className={styles.author}>{item.fromName}</span>
          </div>
        );
      })}
    </div>
  );
}

export function JamReactionBar() {
  const react = useSession((state) => state.react);
  const [expanded, setExpanded] = useState(false);

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      <div className={styles.quickRow} style={{ flexWrap: "wrap" }}>
        {JAM_EMOJIS.map((emoji) => (
          <button
            key={emoji}
            type="button"
            className={styles.emojiBtn}
            onClick={() => void react(emoji)}
            aria-label={`React with ${emoji}`}
          >
            {emoji}
          </button>
        ))}
        <button
          type="button"
          className={`${styles.emojiBtn} ${styles.moreBtn} ${expanded ? styles.moreBtnActive : ""}`}
          onClick={() => setExpanded((prev) => !prev)}
          aria-label="More emojis"
          aria-expanded={expanded}
          title="All emojis / custom emoji"
        >
          <Plus size={15} />
        </button>
      </div>
      {expanded ? (
        <EmojiPickerBody inline onPick={(emoji) => void react(emoji)} />
      ) : null}
    </div>
  );
}

export function JamReactButton({
  className,
  placement = "up",
}: {
  className?: string;
  placement?: "up" | "down";
}) {
  const snapshot = useSession((state) => state.snapshot);
  const react = useSession((state) => state.react);
  const [open, setOpen] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const wrapRef = useRef<HTMLDivElement>(null);

  const active = Boolean(snapshot && snapshot.role !== "none" && snapshot.connected);

  useEffect(() => {
    if (!open) {
      setExpanded(false);
      return;
    }
    const onPointerDown = (event: MouseEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(event.target as Node)) {
        setOpen(false);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpen(false);
    };
    window.addEventListener("mousedown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("mousedown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  useEffect(() => {
    if (!active && open) setOpen(false);
  }, [active, open]);

  if (!active) return null;

  return (
    <div className={styles.wrap} ref={wrapRef}>
      <button
        type="button"
        className={className}
        onClick={() => setOpen((prev) => !prev)}
        aria-label="Send Jam reaction"
        aria-expanded={open}
        title="Send Jam reaction"
      >
        <SmilePlus size={16} />
      </button>
      {open ? (
        <div
          className={`${styles.popover} ${placement === "down" ? styles.popoverDown : styles.popoverUp}`}
          role="menu"
          aria-label="Jam reactions"
        >
          <div className={styles.quickRow}>
            {JAM_EMOJIS.map((emoji) => (
              <button
                key={emoji}
                type="button"
                className={styles.emojiBtn}
                onClick={() => void react(emoji)}
                aria-label={`React with ${emoji}`}
              >
                {emoji}
              </button>
            ))}
            <button
              type="button"
              className={`${styles.emojiBtn} ${styles.moreBtn} ${expanded ? styles.moreBtnActive : ""}`}
              onClick={() => setExpanded((prev) => !prev)}
              aria-label="More emojis"
              aria-expanded={expanded}
              title="All emojis / custom emoji"
            >
              <Plus size={15} />
            </button>
          </div>
          {expanded ? (
            <EmojiPickerBody onPick={(emoji) => void react(emoji)} />
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
