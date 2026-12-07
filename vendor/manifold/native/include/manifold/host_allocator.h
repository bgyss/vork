// Allocation batches whose size is determined by the native container itself.
// A scope borrows its budget. All containers it creates are destroyed inside it.
#pragma once
#include <cstddef>
#include <limits>
#include <memory>
#include <vector>
#include <map>
#include <unordered_set>
#include <unordered_map>
#include <algorithm>

namespace manifold::host {
struct Scope {
  void* owner;
  bool (*acquire)(void*, size_t);
  void (*release)(void*, size_t);
  Scope* previous;
  static inline thread_local Scope* current = nullptr;

  Scope(void* owner, bool (*acquire)(void*, size_t), void (*release)(void*, size_t))
      : owner(owner), acquire(acquire), release(release), previous(current) {
    current = this;
  }
  ~Scope() { current = previous; }
  Scope(const Scope&) = delete;
};

template<class T>
struct Allocator {
  using value_type = T;
  Allocator() noexcept = default;
  template<class U> Allocator(const Allocator<U>&) noexcept {}
  T* allocate(size_t n) {
    if (n > std::numeric_limits<size_t>::max() / sizeof(T)) throw std::bad_array_new_length();
    auto scope = Scope::current;
    if (scope && !scope->acquire(scope->owner, n * sizeof(T))) throw std::bad_alloc();
    try { return std::allocator<T>{}.allocate(n); }
    catch (...) {
      if (scope) scope->release(scope->owner, n * sizeof(T));
      throw;
    }
  }
  void deallocate(T* ptr, size_t n) noexcept {
    std::allocator<T>{}.deallocate(ptr, n);
    if (auto scope = Scope::current) scope->release(scope->owner, n * sizeof(T));
  }
};
template<class T, class U>
bool operator==(const Allocator<T>&, const Allocator<U>&) { return true; }
template<class T, class U>
bool operator!=(const Allocator<T>&, const Allocator<U>&) { return false; }
template<class T> using Vector = std::vector<T, Allocator<T>>;
template<class K, class V> using Map = std::map<K, V, std::less<K>, Allocator<std::pair<const K, V>>>;
template<class K, class V> using HashMap = std::unordered_map<K, V, std::hash<K>, std::equal_to<K>, Allocator<std::pair<const K, V>>>;
template<class K> using HashSet = std::unordered_set<K, std::hash<K>, std::equal_to<K>, Allocator<K>>;

template<class Iterator, class Compare>
void stable_sort(Iterator first, Iterator last, Compare comp,
                 Vector<typename std::iterator_traits<Iterator>::value_type>& scratch) {
  const size_t n = last - first;
  if (n < 2) return;

  for (size_t width = 1; width < n; width *= 2) {
    for (size_t start = 0; start < n; start += 2 * width) {
      auto mid = std::min(start + width, n);
      auto end = std::min(mid + width, n);
      std::merge(first + start, first + mid, first + mid, first + end,
                 scratch.begin() + start, comp);
    }
    std::move(scratch.begin(), scratch.begin() + n, first);
  }
}
template<class Iterator, class Compare>
void stable_sort(Iterator first, Iterator last, Compare comp) {
  if (last - first < 2) return;
  Vector<typename std::iterator_traits<Iterator>::value_type> scratch(last - first);
  stable_sort(first, last, comp, scratch);
}
}  // namespace manifold::host
