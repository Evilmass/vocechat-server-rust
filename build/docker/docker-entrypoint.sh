#!/bin/sh

cd /home/vocechat-server/
if test $# -eq 0; then
  echo "./vocechat-server"
  exec ./vocechat-server
fi
case "$1" in
  *.toml|--*)
    echo "./vocechat-server $*"
    exec ./vocechat-server "$@"
    ;;
  *)
    echo "$*"
    exec "$@"
    ;;
esac
