import { useState } from "react";
import { Bot as BotIcon } from "lucide-react";

export function BotAvatar({
  avatar,
  name,
  size = 36,
  isMainPa = false,
  className = "",
}: {
  avatar?: string | null;
  name: string;
  size?: number;
  isMainPa?: boolean;
  className?: string;
}) {
  const [failed, setFailed] = useState(false);
  const src = (avatar || "/icon.png").trim();
  const radius = size >= 64 ? 18 : size >= 40 ? 12 : size >= 24 ? 8 : 6;

  return (
    <span
      className={`bot-avatar ${isMainPa ? "is-chad-pa" : ""} ${className}`}
      style={{ width: size, height: size, borderRadius: radius }}
      title={name}
    >
      {!failed && src ? (
        <img
          src={src}
          alt={name}
          width={size}
          height={size}
          draggable={false}
          onError={() => setFailed(true)}
        />
      ) : (
        <span className="bot-avatar-fallback" aria-hidden>
          <BotIcon size={Math.max(12, Math.round(size * 0.52))} />
        </span>
      )}
    </span>
  );
}
