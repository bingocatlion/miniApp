import { getRgb } from '@sa/color';

/** Converts an sRGB color to its relative luminance. */
function luminance(color: string) {
  const { r, g, b } = getRgb(color);
  const [red, green, blue] = [r, g, b].map(value => {
    const channel = value / 255;
    return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * red + 0.7152 * green + 0.0722 * blue;
}

/** Computes the contrast ratio between two solid sRGB colors. */
export function contrastRatio(text: string, background: string) {
  const a = luminance(text);
  const b = luminance(background);
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

/** Keeps the requested text color when readable, otherwise selects black or white. */
export function readableBrandText(text: string, background: string) {
  if (contrastRatio(text, background) >= 4.5) return text;
  return contrastRatio('#ffffff', background) >= 4.5 ? '#ffffff' : '#000000';
}
