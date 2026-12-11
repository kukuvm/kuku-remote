import { useEffect, useState } from "react";

export type BuiltinOAuthBrand =
  | "linuxdo"
  | "github"
  | "google"
  | "apple"
  | "feishu"
  | "microsoft"
  | "gitlab"
  | "discord";

export interface OAuthProviderIconProps {
  providerCode?: string | null;
  displayName?: string | null;
  iconUrl?: string | null;
  size?: number;
}

export function resolveBuiltinOAuthBrand(
  providerCode?: string | null,
  displayName?: string | null,
  iconUrl?: string | null
): BuiltinOAuthBrand | null {
  const code = (providerCode ?? "").trim().toLowerCase();
  const name = (displayName ?? "").trim().toLowerCase();
  const url = (iconUrl ?? "").trim().toLowerCase();

  if (
    code === "linuxdo" ||
    code === "linux.do" ||
    code === "linux_do" ||
    code === "linux-do" ||
    name.includes("linux.do") ||
    name.includes("linux do") ||
    url.includes("linux.do")
  ) {
    return "linuxdo";
  }
  if (
    code === "github" ||
    url.includes("github.githubassets.com") ||
    url.includes("github.com/favicon")
  ) {
    return "github";
  }
  if (code === "google" || url.includes("google.com/favicon")) {
    return "google";
  }
  if (code === "apple" || url.includes("apple.com/favicon")) {
    return "apple";
  }
  if (
    code === "feishu" ||
    code === "lark" ||
    url.includes("feishu.cn/favicon") ||
    url.includes("larksuite.com/favicon")
  ) {
    return "feishu";
  }
  if (code === "microsoft" || code === "azure" || code === "entra") {
    return "microsoft";
  }
  if (code === "gitlab") {
    return "gitlab";
  }
  if (code === "discord") {
    return "discord";
  }
  return null;
}

function isPresetExternalHotlink(iconUrl: string): boolean {
  const lower = iconUrl.toLowerCase();
  return (
    lower.includes("data-kuku-oauth") ||
    lower.includes("linux.do/uploads/") ||
    lower.includes("linux.do/favicon") ||
    lower.includes("github.githubassets.com/") ||
    lower.includes("github.com/favicon") ||
    lower.includes("google.com/favicon") ||
    lower.includes("apple.com/favicon") ||
    lower.includes("feishu.cn/favicon") ||
    lower.includes("larksuite.com/favicon")
  );
}

/**
 * Renders an crisp inline vector icon for built-in OAuth providers (Linux.do, GitHub, Google,
 * Apple, Feishu/Lark, Microsoft, GitLab, Discord) with zero external network latency or CSP
 * blockage, and gracefully falls back to a vector badge if a custom `iconUrl` fails to load.
 */
export function OAuthProviderIcon({
  providerCode,
  displayName,
  iconUrl,
  size = 15,
}: OAuthProviderIconProps) {
  const trimmedUrl = (iconUrl ?? "").trim();
  const [imgFailed, setImgFailed] = useState(false);

  useEffect(() => {
    setImgFailed(false);
  }, [trimmedUrl]);

  const brand = resolveBuiltinOAuthBrand(providerCode, displayName, trimmedUrl);
  const shouldUseCustomImg =
    Boolean(trimmedUrl) &&
    !imgFailed &&
    !(brand !== null && isPresetExternalHotlink(trimmedUrl));

  if (shouldUseCustomImg) {
    return (
      <img
        src={trimmedUrl}
        alt=""
        onError={() => setImgFailed(true)}
        style={{
          width: size,
          height: size,
          borderRadius: 3,
          objectFit: "contain",
          flexShrink: 0,
          display: "block",
        }}
      />
    );
  }

  const commonStyle = { flexShrink: 0, display: "block" } as const;

  switch (brand) {
    case "linuxdo":
      return (
        <svg
          viewBox="0 0 120 120"
          width={size}
          height={size}
          aria-hidden="true"
          style={commonStyle}
        >
          <circle
            cx="60"
            cy="60"
            r="56"
            fill="#f0f0f0"
            stroke="rgba(120,120,128,0.35)"
            strokeWidth="4"
          />
          <circle cx="60" cy="60" r="51" fill="#f4f4f5" />
          <path d="M13.99 38 A51 51 0 0 1 106.01 38 Z" fill="#1c1c1e" />
          <path d="M106.01 82 A51 51 0 0 1 13.99 82 Z" fill="#ffb003" />
        </svg>
      );
    case "github":
      return (
        <svg
          viewBox="0 0 24 24"
          width={size}
          height={size}
          fill="currentColor"
          aria-hidden="true"
          style={commonStyle}
        >
          <path d="M12 .5C5.65.5.5 5.65.5 12c0 5.09 3.29 9.4 7.86 10.93.58.1.79-.25.79-.56 0-.27-.01-1.17-.02-2.12-3.2.7-3.88-1.36-3.88-1.36-.52-1.33-1.28-1.68-1.28-1.68-1.05-.71.08-.7.08-.7 1.16.08 1.77 1.19 1.77 1.19 1.03 1.76 2.7 1.25 3.36.96.1-.75.4-1.25.73-1.54-2.55-.29-5.24-1.28-5.24-5.69 0-1.26.45-2.28 1.18-3.09-.12-.29-.51-1.46.11-3.05 0 0 .97-.31 3.17 1.18a11.02 11.02 0 0 1 5.78 0c2.2-1.49 3.16-1.18 3.16-1.18.63 1.59.24 2.76.12 3.05.74.81 1.18 1.83 1.18 3.09 0 4.42-2.69 5.39-5.26 5.68.41.36.78 1.06.78 2.14 0 1.55-.01 2.79-.01 3.17 0 .31.21.67.8.56A11.51 11.51 0 0 0 23.5 12C23.5 5.65 18.35.5 12 .5Z" />
        </svg>
      );
    case "google":
      return (
        <svg
          viewBox="0 0 24 24"
          width={size}
          height={size}
          aria-hidden="true"
          style={commonStyle}
        >
          <path
            d="M22.56 12.25c0-.78-.07-1.53-.2-2.25H12v4.26h5.92a5.06 5.06 0 0 1-2.2 3.32v2.77h3.57c2.08-1.92 3.27-4.74 3.27-8.1Z"
            fill="#4285F4"
          />
          <path
            d="M12 23c2.97 0 5.46-.98 7.28-2.66l-3.57-2.77c-.98.66-2.23 1.06-3.71 1.06-2.86 0-5.29-1.93-6.16-4.53H2.18v2.84A11 11 0 0 0 12 23Z"
            fill="#34A853"
          />
          <path
            d="M5.84 14.1A6.6 6.6 0 0 1 5.5 12c0-.73.13-1.43.34-2.1V7.06H2.18A11 11 0 0 0 1 12c0 1.78.43 3.45 1.18 4.94l3.66-2.84Z"
            fill="#FBBC05"
          />
          <path
            d="M12 5.38c1.62 0 3.06.56 4.21 1.64l3.15-3.15C17.45 2.09 14.97 1 12 1A11 11 0 0 0 2.18 7.06l3.66 2.84c.87-2.6 3.3-4.52 6.16-4.52Z"
            fill="#EA4335"
          />
        </svg>
      );
    case "apple":
      return (
        <svg
          viewBox="0 0 24 24"
          width={size}
          height={size}
          fill="currentColor"
          aria-hidden="true"
          style={commonStyle}
        >
          <path d="M17.05 20.28c-.98.95-2.05.8-3.08.35-1.09-.46-2.09-.48-3.24 0-1.44.62-2.2.44-3.06-.35C2.79 15.25 3.51 7.59 9.05 7.31c1.35.07 2.29.74 3.08.8 1.18-.24 2.31-.93 3.57-.84 1.51.12 2.65.72 3.4 1.8-3.12 1.87-2.38 5.98.48 7.13-.57 1.5-1.31 2.99-2.53 4.08ZM12.03 7.25c-.15-2.23 1.66-4.07 3.74-4.25.29 2.58-2.34 4.5-3.74 4.25Z" />
        </svg>
      );
    case "feishu":
      return (
        <svg
          viewBox="0 0 24 24"
          width={size}
          height={size}
          aria-hidden="true"
          style={commonStyle}
        >
          <path
            d="M4.5 5.2c0-.5.55-.82.98-.56l8.9 5.34-4.15 3.62L4.5 8.6V5.2Z"
            fill="#00D6B9"
          />
          <path
            d="M19.8 6.4 9.1 15.7c-.6.52-1.53.1-1.53-.7V10.8l11.2-5.2c.68-.31 1.43.28 1.03.8Z"
            fill="#3370FF"
          />
          <path
            d="M7.57 14.9 14.8 19.3c.48.3 1.1-.04 1.1-.61v-5.1L7.57 14.9Z"
            fill="#1456F0"
          />
        </svg>
      );
    case "microsoft":
      return (
        <svg
          viewBox="0 0 24 24"
          width={size}
          height={size}
          aria-hidden="true"
          style={commonStyle}
        >
          <rect x="2" y="2" width="9.2" height="9.2" fill="#F25022" />
          <rect x="12.8" y="2" width="9.2" height="9.2" fill="#7FBA00" />
          <rect x="2" y="12.8" width="9.2" height="9.2" fill="#00A4EF" />
          <rect x="12.8" y="12.8" width="9.2" height="9.2" fill="#FFB900" />
        </svg>
      );
    case "gitlab":
      return (
        <svg
          viewBox="0 0 24 24"
          width={size}
          height={size}
          aria-hidden="true"
          style={commonStyle}
        >
          <path
            d="M22.65 14.39 12 22.13 1.35 14.39a.84.84 0 0 1-.3-.94l1.22-3.78 2.44-7.51A.42.42 0 0 1 4.82 2a.43.43 0 0 1 .58 0 .42.42 0 0 1 .11.18l2.44 7.49h8.1l2.44-7.51A.42.42 0 0 1 18.6 2a.43.43 0 0 1 .58 0 .42.42 0 0 1 .11.18l2.44 7.51L23 13.45a.84.84 0 0 1-.35.94Z"
            fill="#FC6D26"
          />
        </svg>
      );
    case "discord":
      return (
        <svg
          viewBox="0 0 24 24"
          width={size}
          height={size}
          aria-hidden="true"
          style={commonStyle}
        >
          <path
            d="M20.32 4.37a19.8 19.8 0 0 0-4.89-1.52.07.07 0 0 0-.08.04c-.21.38-.44.87-.61 1.25a18.27 18.27 0 0 0-5.48 0 12.64 12.64 0 0 0-.62-1.25.08.08 0 0 0-.08-.04c-1.7.29-3.34.81-4.89 1.52a.07.07 0 0 0-.03.03C.53 9.05-.32 13.58.1 18.06a.08.08 0 0 0 .03.05 19.9 19.9 0 0 0 5.99 3.03.08.08 0 0 0 .08-.03c.46-.63.87-1.3 1.22-2a.08.08 0 0 0-.04-.11 13.1 13.1 0 0 1-1.87-.9.08.08 0 0 1-.01-.12c.13-.09.25-.19.37-.29a.07.07 0 0 1 .08-.01c3.93 1.79 8.18 1.79 12.07 0a.07.07 0 0 1 .08.01c.12.1.25.2.37.29a.08.08 0 0 1-.01.13c-.6.35-1.22.65-1.87.89a.08.08 0 0 0-.04.11c.36.7.77 1.37 1.22 2a.08.08 0 0 0 .08.03 19.83 19.83 0 0 0 6-3.03.08.08 0 0 0 .03-.05c.5-5.18-.84-9.68-3.55-13.66a.06.06 0 0 0-.03-.03ZM8.02 15.33c-1.18 0-2.16-1.08-2.16-2.42 0-1.33.96-2.42 2.16-2.42 1.21 0 2.18 1.1 2.16 2.42 0 1.34-.96 2.42-2.16 2.42Zm7.97 0c-1.18 0-2.16-1.08-2.16-2.42 0-1.33.96-2.42 2.16-2.42 1.21 0 2.18 1.1 2.16 2.42 0 1.34-.95 2.42-2.16 2.42Z"
            fill="#5865F2"
          />
        </svg>
      );
    default:
      if (!trimmedUrl) {
        return null;
      }
      return (
        <svg
          viewBox="0 0 24 24"
          width={size}
          height={size}
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
          style={commonStyle}
        >
          <circle cx="12" cy="12" r="9" />
          <path d="M3.6 9h16.8M3.6 15h16.8" />
          <path d="M12 3a14.5 14.5 0 0 0 0 18M12 3a14.5 14.5 0 0 1 0 18" />
        </svg>
      );
  }
}
