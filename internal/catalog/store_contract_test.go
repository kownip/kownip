package catalog_test

import (
	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/metadata"
)

var _ metadata.Store = (*catalog.Store)(nil)
