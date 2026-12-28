import React from "react";

interface BrandMarkProps {
  className?: string;
  strokeWidth?: number;
}

/**
 * Rimless monochrome 3-screen geometric wireframe mark:
 * Left tall portrait screen + right top wide landscape + right bottom smaller landscape.
 */
export const BrandMark: React.FC<BrandMarkProps> = ({
  className = "w-5 h-5",
  strokeWidth = 1.6,
}) => (
  <svg
    viewBox="0 0 24 24"
    fill="none"
    xmlns="http://www.w3.org/2000/svg"
    className={className}
    aria-hidden="true"
  >
    <rect
      x="2.1"
      y="4.1"
      width="5.4"
      height="15.8"
      rx="1.2"
      stroke="currentColor"
      strokeWidth={strokeWidth}
    />
    <rect
      x="10.1"
      y="4.1"
      width="11.8"
      height="7.2"
      rx="1.2"
      stroke="currentColor"
      strokeWidth={strokeWidth}
    />
    <rect
      x="10.1"
      y="14.1"
      width="8.6"
      height="5.8"
      rx="1.2"
      stroke="currentColor"
      strokeWidth={strokeWidth}
    />
  </svg>
);
