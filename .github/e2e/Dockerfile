# A tiny app for the GitHub Actions end-to-end test: nginx serving its version, with /up for the
# health check. HEALTHY=no builds one that never becomes healthy.
FROM public.ecr.aws/docker/library/nginx:alpine
ARG VERSION=v1
ARG HEALTHY=yes
RUN echo "$VERSION" > /usr/share/nginx/html/index.html \
 && if [ "$HEALTHY" = yes ]; then echo ok > /usr/share/nginx/html/up; fi
