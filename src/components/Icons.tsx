// Original inline SVG icons drawn for Boss Detector (no third-party icon assets).

type IconProps = { size?: number; className?: string };

function base(size: number, className?: string) {
  return {
    width: size,
    height: size,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 1.8,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    "aria-hidden": true,
    focusable: "false" as const,
    className,
  };
}

export function Logo({ size = 36 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 40 40" aria-hidden="true" focusable="false">
      <rect x="1" y="1" width="38" height="38" rx="11" fill="#16222e" />
      <path
        d="M8 21c3.2-5.2 7.2-7.8 12-7.8s8.8 2.6 12 7.8c-3.2 5.2-7.2 7.8-12 7.8S11.2 26.2 8 21Z"
        fill="#f4f7fa"
      />
      <circle cx="20" cy="21" r="4.6" fill="#2f6f6a" />
      <circle cx="21.6" cy="19.4" r="1.5" fill="#ffffff" />
      <circle cx="30" cy="10.5" r="3.6" fill="#e07a2f" />
    </svg>
  );
}

export function IconCamera({ size = 18, className }: IconProps) {
  return (
    <svg {...base(size, className)}>
      <path d="M4 8.5h3l1.4-2h7.2l1.4 2h3a1.5 1.5 0 0 1 1.5 1.5v7A1.5 1.5 0 0 1 20 18.5H4A1.5 1.5 0 0 1 2.5 17v-7A1.5 1.5 0 0 1 4 8.5Z" />
      <circle cx="12" cy="13.5" r="3.2" />
    </svg>
  );
}

export function IconShield({ size = 18, className }: IconProps) {
  return (
    <svg {...base(size, className)}>
      <path d="M12 3.2 5 5.8v5.4c0 4.3 2.9 7.6 7 9.6 4.1-2 7-5.3 7-9.6V5.8L12 3.2Z" />
      <path d="m9.2 12 2 2 3.6-3.8" />
    </svg>
  );
}

export function IconWarning({ size = 18, className }: IconProps) {
  return (
    <svg {...base(size, className)}>
      <path d="M12 4.2 21 19.4H3L12 4.2Z" />
      <path d="M12 9.6v4.6" />
      <circle cx="12" cy="16.7" r="0.6" fill="currentColor" stroke="none" />
    </svg>
  );
}

export function IconInfo({ size = 18, className }: IconProps) {
  return (
    <svg {...base(size, className)}>
      <circle cx="12" cy="12" r="8.6" />
      <path d="M12 11v5" />
      <circle cx="12" cy="7.9" r="0.7" fill="currentColor" stroke="none" />
    </svg>
  );
}

export function IconCheck({ size = 18, className }: IconProps) {
  return (
    <svg {...base(size, className)}>
      <path d="m5 12.5 4.3 4.3L19 7" />
    </svg>
  );
}

export function IconTrash({ size = 18, className }: IconProps) {
  return (
    <svg {...base(size, className)}>
      <path d="M5 7h14M9.5 7V4.8h5V7M7.2 7l.9 11.2h7.8L16.8 7M10.3 10.4v4.6M13.7 10.4v4.6" />
    </svg>
  );
}

export function IconPlus({ size = 18, className }: IconProps) {
  return (
    <svg {...base(size, className)}>
      <path d="M12 5v14M5 12h14" />
    </svg>
  );
}

export function IconPause({ size = 18, className }: IconProps) {
  return (
    <svg {...base(size, className)}>
      <path d="M8.5 5.5v13M15.5 5.5v13" strokeWidth={2.4} />
    </svg>
  );
}

export function IconPlay({ size = 18, className }: IconProps) {
  return (
    <svg {...base(size, className)}>
      <path d="M7.5 5.2v13.6L19 12 7.5 5.2Z" />
    </svg>
  );
}

export function IconStop({ size = 18, className }: IconProps) {
  return (
    <svg {...base(size, className)}>
      <rect x="6" y="6" width="12" height="12" rx="2" />
    </svg>
  );
}

export function IconSettings({ size = 18, className }: IconProps) {
  return (
    <svg {...base(size, className)}>
      <circle cx="12" cy="12" r="3" />
      <path d="M12 3.5v2.2M12 18.3v2.2M3.5 12h2.2M18.3 12h2.2M6 6l1.6 1.6M16.4 16.4 18 18M18 6l-1.6 1.6M7.6 16.4 6 18" />
    </svg>
  );
}

export function IconBack({ size = 18, className }: IconProps) {
  return (
    <svg {...base(size, className)}>
      <path d="M14.5 5.5 8 12l6.5 6.5" />
    </svg>
  );
}

export function IconRefresh({ size = 18, className }: IconProps) {
  return (
    <svg {...base(size, className)}>
      <path d="M19.2 12a7.2 7.2 0 1 1-2.1-5.1" />
      <path d="M19.4 4.6v4.2h-4.2" />
    </svg>
  );
}

export function IconEye({ size = 18, className }: IconProps) {
  return (
    <svg {...base(size, className)}>
      <path d="M2.8 12c2.5-4 5.6-6 9.2-6s6.7 2 9.2 6c-2.5 4-5.6 6-9.2 6s-6.7-2-9.2-6Z" />
      <circle cx="12" cy="12" r="2.8" />
    </svg>
  );
}
