export function BotAvatar({ size = 26 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 40 40" aria-hidden="true" className="bot-avatar">
      <circle cx="20" cy="20" r="20" fill="#5556cb" />
      <path d="M20 8v6" stroke="#dcdfff" strokeWidth="2" />
      <circle cx="20" cy="8" r="2.4" fill="#a9ffda" />
      <rect x="6" y="13" width="28" height="19" rx="9" fill="#f7f7ff" />
      <rect x="10" y="17" width="20" height="11" rx="5.5" fill="#242655" />
      <path d="M16 21v3m8-3v3" stroke="#a9ffda" strokeWidth="2.6" strokeLinecap="round" />
    </svg>
  );
}
