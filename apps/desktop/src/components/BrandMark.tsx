import React from "react";

interface BrandMarkProps {
  className?: string;
}

/**
 * Rimless solid 3-screen minimalist mark:
 * Left tall portrait screen + right top wide landscape + right bottom smaller landscape.
 */
export const BrandMark: React.FC<BrandMarkProps> = ({ className = "w-5 h-5" }) => (
  <svg
    viewBox="0 0 24 24"
    fill="none"
    xmlns="http://www.w3.org/2000/svg"
    className={className}
    aria-hidden="true"
  >
    <rect x="2.0" y="3.8" width="5.8" height="16.4" rx="1.5" fill="currentColor" />
    <rect x="10.0" y="3.8" width="12.0" height="7.4" rx="1.5" fill="currentColor" />
    <rect x="10.0" y="13.4" width="8.8" height="6.8" rx="1.5" fill="currentColor" />
  </svg>
);
