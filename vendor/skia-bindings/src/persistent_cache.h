#ifndef NSH_PERSISTENT_CACHE_H
#define NSH_PERSISTENT_CACHE_H

#include <cstddef>

#include "include/core/SkData.h"
#include "include/core/SkRefCnt.h"
#include "include/core/SkString.h"
#include "include/gpu/ganesh/GrContextOptions.h"

struct RustPersistentCacheParam {
    void* data;
    void (*drop)(void*);
    SkData* (*load)(void*, const SkData*);
    void (*store)(void*, const SkData*, const SkData*, const char*, size_t);
};

class RustPersistentCache final : public GrContextOptions::PersistentCache {
public:
    explicit RustPersistentCache(const RustPersistentCacheParam& param);
    ~RustPersistentCache() override;

    sk_sp<SkData> load(const SkData& key) override;
    void store(const SkData& key, const SkData& data) override;
    void store(const SkData& key, const SkData& data, const SkString& description) override;

private:
    RustPersistentCacheParam _param;
};

extern "C" GrContextOptions::PersistentCache* C_RustPersistentCache_New(
    const RustPersistentCacheParam* param);
extern "C" void C_RustPersistentCache_Delete(GrContextOptions::PersistentCache* cache);

#endif
