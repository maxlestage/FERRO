# A made-up `meson`, for the tests: found by its modules, as the real one is.
home=${PYTHONUSERBASE%/.local}
if [ -e "$home/private" ]; then echo "home: seen"; else echo "home: hidden"; fi
case $1 in
--version) echo 1.0.0 ;;
setup) mkdir -p build ;;
compile) cp thing.sh build/thing && chmod +x build/thing ;;
*) echo "unknown: $*" >&2; exit 1 ;;
esac
