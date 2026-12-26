#include "persistent_cache.h"

RustPersistentCache::RustPersistentCache(const RustPersistentCacheParam& param)
    : _param(param) {}

RustPersistentCache::~RustPersistentCache() {
    if (_param.drop) {
        _param.drop(_param.data);
    }
}

sk_sp<SkData> RustPersistentCache::load(const SkData& key) {
    if (!_param.load) {
        return nullptr;
    }
    return sk_sp<SkData>(_param.load(_param.data, &key));
}

void RustPersistentCache::store(const SkData& key, const SkData& data) {
    if (!_param.store) {
        return;
    }
    _param.store(_param.data, &key, &data, "", 0);
}

void RustPersistentCache::store(const SkData& key, const SkData& data, const SkString& description) {
    if (!_param.store) {
        return;
    }
    _param.store(_param.data, &key, &data, description.c_str(), description.size());
}

extern "C" GrContextOptions::PersistentCache* C_RustPersistentCache_New(
    const RustPersistentCacheParam* param) {
    if (!param) {
        return nullptr;
    }
    return new RustPersistentCache(*param);
}

extern "C" void C_RustPersistentCache_Delete(GrContextOptions::PersistentCache* cache) {
    delete cache;
}
