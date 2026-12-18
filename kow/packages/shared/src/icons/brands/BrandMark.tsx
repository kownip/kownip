import type { BrandProps } from './BrandFrame'
import { BRAND_MARKS, type BrandId } from './marks'

/** The mark of a brand (a browser, a platform, an app), in the text colour. `data-brand` names it. */
export function BrandMark({ brand, ...rest }: BrandProps & { brand: BrandId }) {
  const Mark = BRAND_MARKS[brand]
  return <Mark data-brand={brand} {...rest} />
}
